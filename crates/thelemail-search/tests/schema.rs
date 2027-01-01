use rusqlite::Connection;
use thelemail_search::schema::{Prepared, SCHEMA_VERSION, prepare};

fn tables(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'search_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn drop_ocr(conn: &Connection) {
    conn.execute_batch("DROP INDEX search_attachment_queue_ocr_due;")
        .unwrap();
    for column in [
        "ocr_state",
        "ocr_epoch",
        "ocr_pack",
        "ocr_confidence",
        "ocr_low",
        "ocr_from",
        "ocr_to",
        "ocr_langs",
        "ocr_attempts",
        "ocr_next_at",
        "ocr_lease_until",
        "ocr_pages",
        "ocr_slice",
        "ocr_ms",
        "ocr_local",
    ] {
        conn.execute_batch(&format!(
            "ALTER TABLE search_attachment_queue DROP COLUMN {column};"
        ))
        .unwrap();
    }
}

#[test]
fn an_index_from_before_sharing_gains_the_share_tables_and_keeps_its_rows() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Fresh);
    assert!(tables(&conn).contains(&"search_artifacts".to_owned()));
    drop_ocr(&conn);
    conn.execute_batch(
        "DROP TABLE search_artifacts;
         DROP TABLE search_held_claims;
         DROP TABLE search_passages;
         DROP TABLE search_passage_refs;
         DROP TABLE search_vector_uploads;
         DROP TABLE search_vector_index;
         DROP TABLE search_vector_log;
         ALTER TABLE search_coverage DROP COLUMN failures;
         ALTER TABLE search_coverage DROP COLUMN reason;
         INSERT INTO search_sources (kind, source_id, content_rev, metadata_rev, date, size, flags, known_flags)
           VALUES (1, 'm1', 1, 1, 0, 0, 0, 0);
         PRAGMA user_version = 2;",
    )
    .unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Current);
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    let t = tables(&conn);
    assert!(
        t.contains(&"search_artifacts".to_owned()) && t.contains(&"search_held_claims".to_owned())
    );
    let kept: i64 = conn
        .query_row("SELECT count(*) FROM search_sources", [], |r| r.get(0))
        .unwrap();
    assert_eq!(kept, 1);
}

#[test]
fn a_shared_index_gains_the_passage_tables_and_semantic_coverage_columns() {
    let conn = Connection::open_in_memory().unwrap();
    prepare(&conn).unwrap();
    drop_ocr(&conn);
    conn.execute_batch(
        "DROP TABLE search_passages;
         DROP TABLE search_passage_refs;
         DROP TABLE search_vector_uploads;
         DROP TABLE search_vector_index;
         DROP TABLE search_vector_log;
         ALTER TABLE search_coverage DROP COLUMN failures;
         ALTER TABLE search_coverage DROP COLUMN reason;
         INSERT INTO search_sources (kind, source_id, content_rev, metadata_rev, date, size, flags, known_flags)
           VALUES (1, 'm1', 1, 1, 0, 0, 0, 0);
         INSERT INTO search_coverage (source, dimension, state) VALUES (1, 2, 2);
         PRAGMA user_version = 3;",
    )
    .unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Current);
    let t = tables(&conn);
    for table in [
        "search_passages",
        "search_passage_refs",
        "search_vector_uploads",
        "search_vector_index",
        "search_vector_log",
    ] {
        assert!(t.contains(&table.to_owned()), "{table}");
    }
    let (failures, reason): (i64, Option<String>) = conn
        .query_row(
            "SELECT failures, reason FROM search_coverage WHERE source = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((failures, reason), (0, None));
}

#[test]
fn a_semantic_index_gains_the_ocr_columns_and_keeps_its_queue() {
    let conn = Connection::open_in_memory().unwrap();
    prepare(&conn).unwrap();
    drop_ocr(&conn);
    conn.execute_batch(
        "INSERT INTO search_attachment_queue (source_id, attachment_id, content_rev, filename, mime, state, epoch)
           VALUES ('m1', 'a1', 1, 'scan.pdf', 'application/pdf', 2, 1);
         PRAGMA user_version = 4;",
    )
    .unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Current);
    let (state, ocr): (i64, Option<i64>) = conn
        .query_row(
            "SELECT state, ocr_state FROM search_attachment_queue WHERE attachment_id = 'a1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((state, ocr), (2, None));
}

#[test]
fn attachments_given_up_before_their_body_arrived_are_read_again() {
    let conn = Connection::open_in_memory().unwrap();
    prepare(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO search_attachment_queue (source_id, attachment_id, content_rev, filename, mime, state, epoch, reason)
           VALUES ('m1', 'a1', 1, 'scan.png', 'image/png', 5, 1, 'gone'),
                  ('m1', 'a2', 1, 'odd.pdf', 'application/pdf', 5, 1, 'malformed');
         PRAGMA user_version = 5;",
    )
    .unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Current);
    let states: Vec<i64> = conn
        .prepare("SELECT state FROM search_attachment_queue ORDER BY attachment_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(states, [0, 5]);
}

#[test]
fn an_unknown_version_is_rebuilt() {
    let conn = Connection::open_in_memory().unwrap();
    prepare(&conn).unwrap();
    conn.execute_batch("PRAGMA user_version = 1;").unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Incompatible);
    conn.execute_batch("PRAGMA user_version = 9;").unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Incompatible);
}
