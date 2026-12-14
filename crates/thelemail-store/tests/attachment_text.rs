use rusqlite::{Connection, params};
use thelemail_search::attachments::{
    self, Due, MAX_FAILURES, begin, due, orphans, reclaim, refund, retry, settle, strike,
};
use thelemail_search::types::{coverage, dimension};
use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::index::refresh;
use thelemail_store::search_db::{attach, search_db_path};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const GENERATION: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const KEY: [u8; 32] = [7; 32];

const MIME: &str = "From: Mara Calloway <mara@thelemail.test>\r\n\
Subject: Harbour survey\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
Notes attached.\r\n\
--b\r\n\
Content-Type: text/plain; name=\"tides.txt\"\r\n\
Content-Disposition: attachment; filename=\"tides.txt\"\r\n\
\r\n\
High tide at six\r\n\
--b\r\n\
Content-Type: image/png\r\n\
Content-Disposition: inline; filename=\"logo.png\"\r\n\
\r\n\
png\r\n\
--b--\r\n";

fn setup() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn =
        open_account_db(&dir.path().join("offline.db"), &generate_db_key(), ACCOUNT).unwrap();
    attach(
        &conn,
        &search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap(),
        &KEY,
    )
    .unwrap();
    (dir, conn)
}

fn message(conn: &Connection, id: &str, stored_at: &str, mime: Option<&str>) {
    conn.execute(
        "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
         sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox',?2,'Harbour survey','Mara Calloway','mara@thelemail.test','','2026-08-31T10:00:00Z','ok')",
        params![id, stored_at],
    )
    .unwrap();
    if let Some(mime) = mime {
        conn.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             SELECT rowid, ?2, '', 10, 't' FROM messages WHERE id = ?1",
            params![id, mime.as_bytes()],
        )
        .unwrap();
    }
    refresh(conn, id).unwrap();
}

fn text_coverage(conn: &Connection, id: &str) -> Option<i64> {
    conn.query_row(
        "SELECT c.state FROM search_coverage c JOIN search_sources s ON s.id = c.source
         WHERE s.source_id = ?1 AND c.dimension = ?2",
        params![id, dimension::ATTACHMENT_TEXT],
        |r| r.get(0),
    )
    .ok()
}

fn queue_state(conn: &Connection, id: &str) -> Vec<(String, i64, i64)> {
    conn.prepare(
        "SELECT attachment_id, state, failures FROM search_attachment_queue WHERE source_id = ?1 ORDER BY attachment_id",
    )
    .unwrap()
    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

fn hits(conn: &Connection, word: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM search_parts_fts WHERE search_parts_fts MATCH ?1",
        [word],
        |r| r.get(0),
    )
    .unwrap()
}

fn only_due(conn: &Connection) -> Due {
    let mut rows = due(conn, 0, 10).unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.remove(0)
}

#[test]
fn a_body_queues_its_non_inline_attachments_and_a_settle_makes_them_searchable() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 0, 0)]);
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::PENDING));

    let row = only_due(&conn);
    let file =
        thelemail_search::extract::attachment_file(MIME.as_bytes(), &row.attachment_id).unwrap();
    assert_eq!(file.filename, "tides.txt");
    assert!(begin(&conn, &row, 100).unwrap());
    settle(
        &conn,
        &row,
        coverage::COMPLETE,
        None,
        &[("line:1".to_owned(), "High tide at six".to_owned())],
    )
    .unwrap();
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::COMPLETE));
    assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 2, 0)]);
    assert_eq!(hits(&conn, "tide"), 1);
}

#[test]
fn a_message_without_a_body_or_attachments_has_no_attachment_text_row() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", None);
    assert!(queue_state(&conn, "m1").is_empty());
    assert_eq!(text_coverage(&conn, "m1"), None);
    assert!(orphans(&conn, 10).unwrap().is_empty());
}

#[test]
fn a_file_that_keeps_failing_settles_failed_after_three_counted_attempts() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    for attempt in 1..=MAX_FAILURES {
        let row = only_due(&conn);
        assert!(begin(&conn, &row, 100).unwrap());
        let settled = strike(&conn, &row, 0, "closed", coverage::FAILED).unwrap();
        assert_eq!(settled, attempt == MAX_FAILURES);
    }
    assert!(due(&conn, 0, 10).unwrap().is_empty());
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::FAILED));
}

#[test]
fn an_unavailable_parser_never_fails_a_file() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    for _ in 0..10 {
        let row = only_due(&conn);
        assert!(begin(&conn, &row, 100).unwrap());
        refund(&conn, &row, 0, "parser").unwrap();
    }
    assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 0, 0)]);
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::PENDING));
}

#[test]
fn a_waiting_file_is_not_due_before_its_back_off() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    let row = only_due(&conn);
    begin(&conn, &row, 100).unwrap();
    refund(&conn, &row, 5_000, "parser").unwrap();
    assert!(due(&conn, 4_999, 10).unwrap().is_empty());
    assert_eq!(due(&conn, 5_000, 10).unwrap().len(), 1);
    assert_eq!(attachments::next_wake(&conn, 0).unwrap(), Some(5_000));
}

#[test]
fn a_row_left_processing_past_its_lease_returns_with_its_failure_counted() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    for round in 1..=MAX_FAILURES {
        let row = only_due(&conn);
        assert!(begin(&conn, &row, 1_000).unwrap());
        assert_eq!(reclaim(&conn, 999).unwrap(), 0);
        assert_eq!(reclaim(&conn, 1_001).unwrap(), 1);
        if round < MAX_FAILURES {
            assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 0, round)]);
        }
    }
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::FAILED));
}

#[test]
fn retry_clears_failures_and_reasons() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    for _ in 0..2 {
        let row = only_due(&conn);
        begin(&conn, &row, 100).unwrap();
        strike(&conn, &row, 0, "closed", coverage::FAILED).unwrap();
    }
    assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 0, 2)]);
    assert_eq!(retry(&conn).unwrap(), 1);
    assert_eq!(queue_state(&conn, "m1"), [("mime:0".to_owned(), 0, 0)]);
    let reason: Option<String> = conn
        .query_row("SELECT reason FROM search_attachment_queue", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(reason, None);
}

#[test]
fn a_pending_text_row_without_queue_rows_is_an_orphan_of_cause_rows() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    conn.execute("DELETE FROM search_attachment_queue", [])
        .unwrap();
    let found = orphans(&conn, 10).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].cause, "rows");
}

#[test]
fn queue_rows_from_another_revision_make_an_orphan_of_cause_revision() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    conn.execute(
        "UPDATE search_attachment_queue SET content_rev = content_rev + 100",
        [],
    )
    .unwrap();
    let found = orphans(&conn, 10).unwrap();
    assert_eq!(found[0].cause, "revision");
}

#[test]
fn a_deleted_message_drops_its_queue_rows() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    conn.execute("UPDATE messages SET deleted = 1 WHERE id = 'm1'", [])
        .unwrap();
    assert!(queue_state(&conn, "m1").is_empty());
}

#[test]
fn newer_mail_is_extracted_first() {
    let (_dir, conn) = setup();
    message(&conn, "old", "2026-01-01T10:00:00Z", Some(MIME));
    message(&conn, "new", "2026-11-01T10:00:00Z", Some(MIME));
    let rows = due(&conn, 0, 10).unwrap();
    assert_eq!(rows[0].source_id, "new");
    assert_eq!(rows[1].source_id, "old");
}

#[test]
fn extracted_text_survives_a_content_revision_bump() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", Some(MIME));
    let row = only_due(&conn);
    begin(&conn, &row, 100).unwrap();
    settle(
        &conn,
        &row,
        coverage::COMPLETE,
        None,
        &[("line:1".to_owned(), "High tide at six".to_owned())],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attachments (id, message_rowid, ordinal, pointer_path, pointer_size, is_inline, header_loaded, filename, content_type, disposition, plaintext_size) \
         SELECT 'att-1', rowid, 0, '/v1/blobs/x', 10, 0, 1, 'chart.pdf', 'application/pdf', 'attachment', 10 FROM messages WHERE id = 'm1'",
        [],
    )
    .unwrap();
    refresh(&conn, "m1").unwrap();
    assert_eq!(hits(&conn, "tide"), 1);
    assert_eq!(
        queue_state(&conn, "m1"),
        [("att-1".to_owned(), 0, 0), ("mime:0".to_owned(), 2, 0)]
    );
    assert_eq!(text_coverage(&conn, "m1"), Some(coverage::PENDING));
}

#[test]
fn separate_attachments_queue_before_the_body_arrives() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z", None);
    conn.execute(
        "INSERT INTO attachments (id, message_rowid, ordinal, pointer_path, pointer_size, is_inline, header_loaded, filename, content_type, disposition, plaintext_size) \
         SELECT 'att-1', rowid, 0, '/v1/blobs/x', 10, 0, 0, '', '', '', 0 FROM messages WHERE id = 'm1'",
        [],
    )
    .unwrap();
    refresh(&conn, "m1").unwrap();
    assert_eq!(queue_state(&conn, "m1"), [("att-1".to_owned(), 0, 0)]);
}
