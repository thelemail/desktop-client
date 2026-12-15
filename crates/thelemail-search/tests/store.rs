use std::collections::BTreeMap;

use rusqlite::Connection;
use thelemail_search::compile::{Grouping, QueryContext, Sort};
use thelemail_search::engine::{Engine, PageError, QueryOptions};
use thelemail_search::query::{QuerySnapshot, parse_query};
use thelemail_search::types::{
    Participant, PutResult, SearchDocument, SourceKey, SourceMetadata, coverage, dimension, field,
    flag, kind, role,
};
use thelemail_search::{functions, history, schema, writer};

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    functions::register(&conn).unwrap();
    schema::prepare(&conn).unwrap();
    conn
}

fn doc(id: &str, subject: &str, body: Option<&str>) -> SearchDocument {
    let mut cov = BTreeMap::from([(dimension::METADATA, coverage::COMPLETE)]);
    cov.insert(
        dimension::BODY,
        if body.is_some() {
            coverage::COMPLETE
        } else {
            coverage::PENDING
        },
    );
    SearchDocument {
        kind: kind::MESSAGE,
        source_id: id.to_owned(),
        content_revision: if body.is_some() { 2 } else { 1 },
        metadata_revision: 1,
        thread_id: Some(format!("t-{id}")),
        message_id: None,
        list_id: None,
        date: 1_000,
        size: 10,
        flags: flag::INBOX,
        known_flags: flag::ALL,
        collections: Vec::new(),
        subject: Some(subject.to_owned()),
        participants: vec![Participant {
            role: role::FROM,
            name: "Ada Calloway".into(),
            address: "ada@calloway.test".into(),
        }],
        attachments: Vec::new(),
        parts: body
            .map(|b| {
                vec![thelemail_search::types::Part {
                    field: field::BODY,
                    text: b.into(),
                    attachment_id: None,
                    locator: None,
                    place: None,
                }]
            })
            .unwrap_or_default(),
        coverage: cov,
        size_version: Some(1),
        warnings: 0,
    }
}

fn snapshot() -> QuerySnapshot {
    QuerySnapshot {
        now: 0,
        time_zone: "UTC".into(),
    }
}

fn run(engine: &mut Engine, conn: &Connection, input: &str) -> (u64, Vec<String>, i64) {
    let query = parse_query(input, &snapshot()).unwrap();
    let summary = engine
        .run(
            conn,
            &query,
            &QueryContext::default(),
            QueryOptions::new(Sort::Relevance, Grouping::Message),
        )
        .unwrap();
    let ids = engine
        .page(conn, summary.id, 0)
        .unwrap()
        .into_iter()
        .map(|r| r.group.best.source_id)
        .collect();
    (summary.id, ids, summary.incomplete)
}

#[test]
fn a_body_replaces_the_preview_and_negation_waits_for_it() {
    let conn = database();
    assert_eq!(
        writer::put(&conn, &doc("m1", "Quarterly budget", None)).unwrap(),
        PutResult::Inserted
    );
    let mut engine = Engine::new();
    assert!(run(&mut engine, &conn, "plumber").1.is_empty());
    assert_eq!(run(&mut engine, &conn, "plumber").2, 1);
    assert!(run(&mut engine, &conn, "budget -plumber").1.is_empty());
    assert_eq!(
        writer::put(
            &conn,
            &doc("m1", "Quarterly budget", Some("call the plumber"))
        )
        .unwrap(),
        PutResult::Replaced
    );
    assert_eq!(run(&mut engine, &conn, "plumber").1, vec!["m1"]);
    assert!(run(&mut engine, &conn, "budget -plumber").1.is_empty());
    assert_eq!(run(&mut engine, &conn, "budget -invoice").1, vec!["m1"]);
    assert_eq!(
        writer::put(&conn, &doc("m1", "Quarterly budget", None)).unwrap(),
        PutResult::Stale
    );
}

#[test]
fn metadata_updates_flags_without_touching_text() {
    let conn = database();
    writer::put(&conn, &doc("m1", "Quarterly budget", Some("numbers"))).unwrap();
    let mut engine = Engine::new();
    assert!(run(&mut engine, &conn, "is:starred").1.is_empty());
    let meta = SourceMetadata {
        metadata_revision: 2,
        thread_id: Some("t-m1".into()),
        date: 1_000,
        flags: flag::INBOX | flag::STARRED,
        known_flags: flag::ALL,
        collections: Vec::new(),
    };
    assert_eq!(
        writer::update_metadata(&conn, &SourceKey::message("m1"), &meta).unwrap(),
        PutResult::Metadata
    );
    assert_eq!(run(&mut engine, &conn, "is:starred budget").1, vec!["m1"]);
    assert_eq!(
        writer::update_metadata(&conn, &SourceKey::message("m1"), &meta).unwrap(),
        PutResult::Unchanged
    );
}

#[test]
fn deleting_a_source_removes_it_and_invalidates_sessions() {
    let conn = database();
    writer::put(&conn, &doc("m1", "Quarterly budget", Some("numbers"))).unwrap();
    writer::put(&conn, &doc("m2", "Budget review", Some("numbers"))).unwrap();
    let mut engine = Engine::new();
    let (id, ids, _) = run(&mut engine, &conn, "budget");
    assert_eq!(ids.len(), 2);
    let internal = writer::delete(&conn, &SourceKey::message("m1"))
        .unwrap()
        .unwrap();
    engine.invalidate(&conn, internal);
    assert_eq!(
        engine.page(&conn, id, 0).unwrap_err(),
        PageError::Invalidated
    );
    assert_eq!(run(&mut engine, &conn, "budget").1, vec!["m2"]);
    let left: i64 = conn
        .query_row("SELECT count(*) FROM search_parts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 3);
    engine.close_all(&conn);
}

#[test]
fn rows_carry_excerpts_and_completions_find_people() {
    let conn = database();
    writer::put(
        &conn,
        &doc(
            "m1",
            "Quarterly budget",
            Some("The plumber's estimate for the bathroom"),
        ),
    )
    .unwrap();
    let mut engine = Engine::new();
    let query = parse_query("plumber", &snapshot()).unwrap();
    let summary = engine
        .run(
            &conn,
            &query,
            &QueryContext::default(),
            QueryOptions::new(Sort::Relevance, Grouping::Thread),
        )
        .unwrap();
    let row = engine.page(&conn, summary.id, 0).unwrap().remove(0);
    assert_eq!(row.subject.as_deref(), Some("Quarterly budget"));
    assert_eq!(row.from.as_ref().unwrap().address, "ada@calloway.test");
    let excerpt = row.excerpt.unwrap();
    assert_eq!(excerpt.field, Some(field::BODY));
    assert_eq!(excerpt.spans.len(), 1);
    let completions = engine.complete(&conn, "ada").unwrap();
    assert_eq!(completions.people[0].address, "ada@calloway.test");
    let completions = engine.complete(&conn, "plu").unwrap();
    assert_eq!(completions.terms, vec!["plumber"]);
}

#[test]
fn misspellings_get_suggestions() {
    let conn = database();
    writer::put(
        &conn,
        &doc("m1", "Quarterly budget", Some("forecast meeting")),
    )
    .unwrap();
    let mut engine = Engine::new();
    let query = parse_query("forcast", &snapshot()).unwrap();
    let summary = engine
        .run(
            &conn,
            &query,
            &QueryContext::default(),
            QueryOptions::new(Sort::Relevance, Grouping::Thread),
        )
        .unwrap();
    assert_eq!(summary.matches, 0);
    assert_eq!(summary.suggestions[0].replacement, "forecast");
}

#[test]
fn history_keeps_the_newest_thirty_without_repeats() {
    let conn = database();
    let day = 24 * 60 * 60 * 1000;
    history::add(&conn, "old", 0).unwrap();
    for i in 0..35 {
        history::add(&conn, &format!("q{i}"), 40 * day + i).unwrap();
    }
    history::add(&conn, "  q34 ", 40 * day + 100).unwrap();
    let list = history::list(&conn, 40 * day + 200).unwrap();
    assert_eq!(list.len(), 30);
    assert_eq!(list[0], "q34");
    assert_eq!(list.iter().filter(|q| *q == "q34").count(), 1);
    assert!(!list.contains(&"old".to_owned()));
}
