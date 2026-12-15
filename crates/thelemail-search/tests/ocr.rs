use std::collections::BTreeMap;

use rusqlite::Connection;
use thelemail_search::attachments::{self as queue, OCR_PACK, OcrDue, Queued};
use thelemail_search::share::{self, claim, state};
use thelemail_search::types::{
    Part, Participant, SearchDocument, SourceKey, coverage, dimension, field, flag, kind, role,
};
use thelemail_search::{functions, schema, writer};

const M1: &str = "0c6f2d7e-1111-4a2b-9c3d-000000000001";

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    functions::register(&conn).unwrap();
    schema::prepare(&conn).unwrap();
    conn
}

fn doc(id: &str, rev: i64) -> SearchDocument {
    SearchDocument {
        kind: kind::MESSAGE,
        source_id: id.to_owned(),
        content_revision: rev,
        metadata_revision: 1,
        thread_id: Some(format!("t-{id}")),
        message_id: None,
        list_id: None,
        date: 1_000,
        size: 10,
        flags: flag::INBOX,
        known_flags: flag::ALL,
        collections: Vec::new(),
        subject: Some("Harbour dues".to_owned()),
        participants: vec![Participant {
            role: role::FROM,
            name: "Mara Calloway".into(),
            address: "mara@thelemail.test".into(),
        }],
        attachments: Vec::new(),
        parts: vec![Part {
            field: field::BODY,
            text: "Scans attached".into(),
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

fn seeded(files: &[(&str, &str, &str)]) -> Connection {
    let conn = database();
    writer::put(&conn, &doc(M1, 2)).unwrap();
    let items: Vec<Queued> = files
        .iter()
        .map(|(id, name, mime)| Queued {
            attachment_id: (*id).to_owned(),
            filename: (*name).to_owned(),
            mime: (*mime).to_owned(),
        })
        .collect();
    queue::queue(&conn, M1, 2, &items).unwrap();
    conn
}

fn extracted(conn: &Connection, attachment_id: &str, state: i64, text: &str, ocr: bool) {
    let due = queue::due(conn, i64::MAX, 10)
        .unwrap()
        .into_iter()
        .find(|d| d.attachment_id == attachment_id)
        .unwrap();
    let parts = if text.is_empty() {
        Vec::new()
    } else {
        vec![("page:1".to_owned(), text.to_owned())]
    };
    queue::settle(conn, &due, state, None, &parts).unwrap();
    if ocr {
        queue::ocr_candidate(conn, M1, attachment_id, 2).unwrap();
    }
}

fn ocr_due(conn: &Connection) -> OcrDue {
    queue::ocr_due(conn, i64::MAX, 1, false).unwrap().remove(0)
}

fn hits(conn: &Connection, word: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM search_parts_fts WHERE search_parts_fts MATCH ?1",
        [word],
        |r| r.get(0),
    )
    .unwrap()
}

fn coverage_of(conn: &Connection, dim: i64) -> Option<i64> {
    conn.query_row(
        "SELECT c.state FROM search_coverage c JOIN search_sources s ON s.id = c.source WHERE s.source_id = ?1 AND c.dimension = ?2",
        rusqlite::params![M1, dim],
        |r| r.get(0),
    )
    .ok()
}

fn ocr_coverage(conn: &Connection) -> Option<i64> {
    coverage_of(conn, dimension::OCR)
}

#[test]
fn an_image_read_by_ocr_counts_its_text_as_indexed() {
    let conn = seeded(&[("a1", "photo.png", "image/png")]);
    extracted(&conn, "a1", coverage::UNSUPPORTED, "", true);
    assert_eq!(
        coverage_of(&conn, dimension::ATTACHMENT_TEXT),
        Some(coverage::UNSUPPORTED)
    );

    let due = ocr_due(&conn);
    writer::put_ocr_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        "ocr:image",
        1_000_001,
        "Quittung",
    )
    .unwrap();
    queue::ocr_page(&conn, &due, 1, Some(90), 500).unwrap();
    queue::ocred(&conn, &due, coverage::COMPLETE, 90).unwrap();

    assert_eq!(
        coverage_of(&conn, dimension::ATTACHMENT_TEXT),
        Some(coverage::COMPLETE)
    );
    assert_eq!(ocr_coverage(&conn), Some(coverage::COMPLETE));
}

#[test]
fn pages_are_written_and_the_scan_settles_with_its_range_and_confidence() {
    let conn = seeded(&[("a1", "scan.pdf", "application/pdf")]);
    extracted(&conn, "a1", coverage::COMPLETE, "", true);
    assert_eq!(ocr_coverage(&conn), Some(coverage::PENDING));

    let due = ocr_due(&conn);
    assert_eq!(due.from, 1);
    writer::put_ocr_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        "ocr:page:1",
        1_000_001,
        "Rechnung",
    )
    .unwrap();
    queue::ocr_page(&conn, &due, 1, Some(80), 900).unwrap();
    let due = ocr_due(&conn);
    assert_eq!((due.from, due.slice, due.ms), (2, 1, 900));
    writer::put_ocr_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        "ocr:page:2",
        1_000_002,
        "Hafengebühr",
    )
    .unwrap();
    queue::ocr_page(&conn, &due, 2, Some(40), 700).unwrap();
    queue::ocred(&conn, &due, coverage::COMPLETE, 70).unwrap();

    assert_eq!(hits(&conn, "Rechnung"), 1);
    assert_eq!(hits(&conn, "Hafengebühr"), 1);
    assert_eq!(ocr_coverage(&conn), Some(coverage::COMPLETE));
    let row: (i64, i64, i64, i64, String, i64) = conn
        .query_row(
            "SELECT ocr_from, ocr_to, ocr_confidence, ocr_low, ocr_pack, ocr_epoch FROM search_attachment_queue",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .unwrap();
    assert_eq!(row, (1, 2, 60, 1, OCR_PACK.to_owned(), 1));
    assert!(
        queue::ocr_due(&conn, i64::MAX, 1, false)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn extracting_again_keeps_the_ocr_text() {
    let conn = seeded(&[("a1", "scan.pdf", "application/pdf")]);
    extracted(&conn, "a1", coverage::COMPLETE, "", true);
    writer::put_ocr_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        "ocr:page:1",
        1_000_001,
        "Rechnung",
    )
    .unwrap();
    writer::put_attachment_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        &[("page:1".to_owned(), "cover sheet".to_owned())],
    )
    .unwrap();
    assert_eq!(hits(&conn, "Rechnung"), 1);
    assert_eq!(hits(&conn, "cover"), 1);
}

#[test]
fn a_partial_scan_continues_from_where_it_stopped() {
    let conn = seeded(&[("a1", "long.pdf", "application/pdf")]);
    extracted(&conn, "a1", coverage::COMPLETE, "", true);
    let due = ocr_due(&conn);
    queue::ocr_page(&conn, &due, 50, Some(90), 59_000).unwrap();
    queue::ocred(&conn, &due, coverage::PARTIAL, 60).unwrap();
    assert_eq!(ocr_coverage(&conn), Some(coverage::PARTIAL));
    assert_eq!(queue::ocr_partial(&conn).unwrap(), 1);

    assert_eq!(queue::continue_ocr(&conn).unwrap(), 1);
    let due = ocr_due(&conn);
    assert_eq!((due.from, due.slice, due.ms), (51, 0, 0));
    assert_eq!(ocr_coverage(&conn), Some(coverage::PENDING));
}

#[test]
fn images_and_poor_pdfs_are_backfilled_but_text_pdfs_are_not() {
    let conn = seeded(&[
        ("a1", "photo.JPG", "application/octet-stream"),
        ("a2", "scan.pdf", "application/pdf"),
        ("a3", "report.pdf", "application/pdf"),
        ("a4", "notes.txt", "text/plain"),
    ]);
    extracted(&conn, "a1", coverage::UNSUPPORTED, "", false);
    extracted(&conn, "a2", coverage::COMPLETE, "", false);
    extracted(&conn, "a3", coverage::COMPLETE, "Quarterly figures", false);
    extracted(&conn, "a4", coverage::COMPLETE, "plain words", false);
    assert_eq!(queue::ocr_backfill(&conn).unwrap(), 2);
    let ids: Vec<String> = queue::ocr_due(&conn, i64::MAX, 10, false)
        .unwrap()
        .into_iter()
        .map(|d| d.attachment_id)
        .collect();
    assert_eq!(ids, ["a1", "a2"]);
}

#[test]
fn a_shared_index_reads_only_claimed_or_local_scans() {
    let conn = seeded(&[("a1", "scan.png", "image/png")]);
    extracted(&conn, "a1", coverage::UNSUPPORTED, "", true);
    assert!(queue::ocr_due(&conn, i64::MAX, 1, true).unwrap().is_empty());
    share::hold(&conn, "c1", i64::MAX, &[(claim::OCR, M1.to_owned(), 2)]).unwrap();
    assert_eq!(queue::ocr_due(&conn, i64::MAX, 1, true).unwrap().len(), 1);
    share::clear_held(&conn).unwrap();
    share::set(&conn, M1, 2, state::LOCAL, Some("tooLarge")).unwrap();
    assert_eq!(queue::ocr_due(&conn, i64::MAX, 1, true).unwrap().len(), 1);
}

#[test]
fn reading_again_with_fewer_languages_drops_the_old_text() {
    let conn = seeded(&[("a1", "scan.png", "image/png")]);
    extracted(&conn, "a1", coverage::UNSUPPORTED, "", true);
    let due = ocr_due(&conn);
    writer::put_ocr_text(
        &conn,
        &SourceKey::message(M1),
        "a1",
        "ocr:image",
        1_000_001,
        "Rechnunq",
    )
    .unwrap();
    queue::ocr_page(&conn, &due, 1, Some(30), 500).unwrap();
    queue::ocred(&conn, &due, coverage::COMPLETE, 60).unwrap();
    share::set(&conn, M1, 2, state::UPLOADED, None).unwrap();

    assert!(queue::narrow_ocr(&conn, M1, "a1", Some("deu")).unwrap());
    assert_eq!(hits(&conn, "Rechnunq"), 0);
    let scan = queue::ocr_scan(&conn, M1, "a1").unwrap().unwrap();
    assert_eq!(
        (scan.state, scan.langs.as_deref()),
        (coverage::PENDING, Some("deu"))
    );
    let due = queue::ocr_due(&conn, i64::MAX, 1, true).unwrap().remove(0);
    assert_eq!((due.from, due.langs.as_deref()), (1, Some("deu")));
    queue::ocr_page(&conn, &due, 1, Some(88), 400).unwrap();
    queue::ocred(&conn, &due, coverage::COMPLETE, 60).unwrap();
    assert_eq!(share::get(&conn, M1).unwrap().unwrap().state, state::DUE);
}

#[test]
fn an_unfinished_scan_keeps_the_claim_open() {
    let conn = seeded(&[("a1", "scan.png", "image/png")]);
    assert!(queue::ocr_pending(&conn, M1, 2).unwrap());
    extracted(&conn, "a1", coverage::UNSUPPORTED, "", true);
    assert!(queue::ocr_pending(&conn, M1, 2).unwrap());
    let due = ocr_due(&conn);
    queue::ocred(&conn, &due, coverage::FAILED, 60).unwrap();
    assert!(!queue::ocr_pending(&conn, M1, 2).unwrap());
}

#[test]
fn a_viewed_attachment_finds_its_scan_by_name_when_indexed_from_the_body() {
    let conn = seeded(&[
        ("mime:0", "scan.png", "image/png"),
        ("mime:1", "notes.txt", "text/plain"),
        ("mime:2", "scan.png", "image/png"),
    ]);
    let found = |id: &str, name: Option<&str>, nth: i64| {
        queue::ocr_target(&conn, M1, id, name, nth).unwrap()
    };
    assert_eq!(found("mime:1", None, 0).as_deref(), Some("mime:1"));
    assert_eq!(
        found("9b1e0c55-server", Some("scan.png"), 0).as_deref(),
        Some("mime:0")
    );
    assert_eq!(
        found("9b1e0c56-server", Some("scan.png"), 1).as_deref(),
        Some("mime:2")
    );
    assert_eq!(found("9b1e0c57-server", Some("scan.png"), 2), None);
    assert_eq!(found("9b1e0c58-server", Some("other.png"), 0), None);
    assert_eq!(found("9b1e0c59-server", None, 0), None);
}
