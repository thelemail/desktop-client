use std::collections::BTreeMap;

use rusqlite::Connection;
use thelemail_embed::{DIMENSIONS, encode_half};
use thelemail_search::compile::{Grouping, QueryContext, Sort};
use thelemail_search::engine::{Channel, Engine, QueryOptions};
use thelemail_search::meaning::{MATRIX_CAPACITY, MeaningError, MeaningOptions};
use thelemail_search::passages::{self, LocalPassage, LocalRef};
use thelemail_search::query::{Eligibility, QuerySnapshot, parse_query};
use thelemail_search::types::{
    Participant, SearchDocument, coverage, dimension, field, flag, kind, role,
};
use thelemail_search::{functions, schema, writer};

const EPOCH: i64 = 77;
const MODEL: i64 = 5;

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    functions::register(&conn).unwrap();
    schema::prepare(&conn).unwrap();
    conn
}

fn doc(id: &str, date: i64, body: &str) -> SearchDocument {
    SearchDocument {
        kind: kind::MESSAGE,
        source_id: id.to_owned(),
        content_revision: 2,
        metadata_revision: 1,
        thread_id: Some(format!("t-{id}")),
        message_id: None,
        list_id: None,
        date,
        size: 10,
        flags: flag::INBOX,
        known_flags: flag::ALL,
        collections: Vec::new(),
        subject: Some("Weekly note".to_owned()),
        participants: vec![Participant {
            role: role::FROM,
            name: "Ada Calloway".into(),
            address: "ada@calloway.test".into(),
        }],
        attachments: Vec::new(),
        parts: vec![thelemail_search::types::Part {
            field: field::BODY,
            text: body.into(),
            attachment_id: None,
            locator: None,
            place: None,
        }],
        coverage: BTreeMap::from([
            (dimension::METADATA, coverage::COMPLETE),
            (dimension::BODY, coverage::COMPLETE),
        ]),
        size_version: Some(1),
        warnings: 0,
    }
}

fn unit(a: f32, b: f32) -> [f32; DIMENSIONS] {
    let mut v = [0.0; DIMENSIONS];
    v[0] = a;
    v[1] = b;
    v
}

fn embed(conn: &Connection, id: &str, vector: [f32; DIMENSIONS]) {
    let source: i64 = conn
        .query_row(
            "SELECT id FROM search_sources WHERE source_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    let (_, parts) = passages::input(conn, source).unwrap();
    let part = &parts[0];
    let passage = LocalPassage {
        field: i64::from(part.field),
        attachment_id: None,
        place: None,
        refs: vec![LocalRef {
            part: part.ordinal,
            start: 0,
            end: thelemail_embed::utf16_len(&part.text) as i64,
        }],
        vector: encode_half(&vector),
    };
    assert!(passages::put(conn, source, 2, EPOCH, &[passage], None).unwrap());
}

fn mail() -> Connection {
    let conn = database();
    writer::put(&conn, &doc("m1", 3_000, "The harbour pilot boards at dawn")).unwrap();
    writer::put(&conn, &doc("m2", 2_000, "Ferry timetable for the winter")).unwrap();
    writer::put(&conn, &doc("m3", 1_000, "Harbour schedule moves to noon")).unwrap();
    passages::adopt(&conn, EPOCH, MODEL).unwrap();
    passages::seed(&conn).unwrap();
    embed(&conn, "m1", unit(1.0, 0.0));
    embed(&conn, "m2", unit(0.0, 1.0));
    embed(&conn, "m3", unit(0.8, 0.6));
    assert!(passages::promote(&conn).unwrap());
    conn
}

struct Found {
    ids: Vec<String>,
    channels: Vec<Option<Channel>>,
    passages: Vec<Option<String>>,
}

fn similar(conn: &Connection, input: &str, vector: [f32; DIMENSIONS]) -> (i64, Found) {
    let snapshot = QuerySnapshot {
        now: 0,
        time_zone: "UTC".into(),
    };
    let query = parse_query(input, &snapshot).unwrap();
    let ctx = QueryContext::default();
    let mut engine = Engine::new();
    let exact = engine
        .run(
            conn,
            &query,
            &ctx,
            QueryOptions::new(Sort::Relevance, Grouping::Thread),
        )
        .unwrap();
    let epoch = passages::scan_epoch(conn, MODEL).unwrap().unwrap();
    let summary = engine
        .meaning(
            conn,
            &query,
            &ctx,
            MeaningOptions {
                group: Grouping::Thread,
                exclude: Some(exact.id),
                vector: &vector,
                epoch,
                capacity: MATRIX_CAPACITY,
            },
        )
        .unwrap();
    let rows = engine.page(conn, summary.id, 0).unwrap();
    (
        exact.matches,
        Found {
            ids: rows
                .iter()
                .map(|r| r.group.best.source_id.clone())
                .collect(),
            channels: rows.iter().map(|r| r.channel).collect(),
            passages: rows
                .iter()
                .map(|r| r.passage.as_ref().map(|p| p.text.clone()))
                .collect(),
        },
    )
}

#[test]
fn similar_mail_ranks_by_meaning_and_labels_the_channel() {
    let conn = mail();
    let (exact, found) = similar(&conn, "harbour boats", unit(1.0, 0.0));
    assert_eq!(exact, 0);
    assert_eq!(found.ids[..2], ["m1", "m3"]);
    assert_eq!(
        found.channels[..2],
        [Some(Channel::Both), Some(Channel::Both)]
    );
    assert_eq!(
        found.passages[0].as_deref(),
        Some("The harbour pilot boards at dawn")
    );
    if let Some(at) = found.ids.iter().position(|id| id == "m2") {
        assert_eq!(found.channels[at], Some(Channel::Meaning));
    }
}

#[test]
fn exact_matches_are_left_out_of_similar_mail() {
    let conn = mail();
    let (exact, found) = similar(&conn, "harbour pilot", unit(1.0, 0.0));
    assert_eq!(exact, 1);
    assert!(!found.ids.contains(&"m1".to_owned()));
    assert_eq!(found.ids[0], "m3");
}

#[test]
fn identifier_and_address_queries_get_no_similar_mail() {
    let snapshot = QuerySnapshot {
        now: 0,
        time_zone: "UTC".into(),
    };
    for input in [
        "from:ada@calloway.test",
        "\"harbour pilot\"",
        "harbour OR ferry",
        "harb*",
        "INV-2041",
    ] {
        let query = parse_query(input, &snapshot).unwrap();
        assert_eq!(query.eligibility, Eligibility::Words, "{input}");
    }
    let conn = mail();
    let query = parse_query("harbour OR ferry", &snapshot).unwrap();
    let mut engine = Engine::new();
    let epoch = passages::scan_epoch(&conn, MODEL).unwrap().unwrap();
    let vector = unit(1.0, 0.0);
    let refused = engine.meaning(
        &conn,
        &query,
        &QueryContext::default(),
        MeaningOptions {
            group: Grouping::Thread,
            exclude: None,
            vector: &vector,
            epoch,
            capacity: MATRIX_CAPACITY,
        },
    );
    assert!(matches!(refused, Err(MeaningError::Words)));
}

#[test]
fn editing_a_message_drops_its_vectors_until_embedded_again() {
    let conn = mail();
    writer::put(&conn, &{
        let mut d = doc("m3", 1_000, "Lunch menu");
        d.content_revision = 3;
        d
    })
    .unwrap();
    let (_, found) = similar(&conn, "harbour boats", unit(1.0, 0.0));
    assert!(!found.ids.contains(&"m3".to_owned()));
}
