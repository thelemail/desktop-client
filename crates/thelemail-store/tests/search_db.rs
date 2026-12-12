use rusqlite::{Connection, params};
use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::search_db::{
    attach, detach, dirty_count, drain_dirty, is_attached, remove_other_generations, search_db_path,
};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const GENERATION: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const OLD_GENERATION: &str = "99999999-8888-7777-6666-555555555555";
const KEY: [u8; 32] = [42; 32];

fn seed(conn: &Connection, id: &str, subject: &str) {
    conn.execute(
        "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
         sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox','2026-08-31T10:00:00Z',?2,'Mara Calloway','mara@thelemail.test','','2026-08-31T10:00:00Z','ok')",
        params![id, subject],
    )
    .expect("insert message");
}

fn mirror(dir: &std::path::Path) -> Connection {
    open_account_db(&dir.join("offline.db"), &generate_db_key(), ACCOUNT).expect("open mirror")
}

fn sources(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT source_id FROM search_sources ORDER BY source_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn the_index_lives_in_its_own_encrypted_file() {
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    let path = search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    assert!(attach(&conn, &path, &KEY).unwrap());
    seed(&conn, "m1", "Quarterly harpsichord recital");
    thelemail_store::index::refresh(&conn, "m1").unwrap();
    detach(&conn).unwrap();

    let head = std::fs::read(&path).unwrap();
    assert!(!head.starts_with(b"SQLite format 3"));
    let mirror_tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'search_sources'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mirror_tables, 0);

    let standalone = Connection::open(&path).unwrap();
    standalone
        .pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    assert_eq!(sources(&standalone), ["m1"]);

    let wrong = Connection::open(&path).unwrap();
    wrong
        .pragma_update(None, "key", format!("x'{}'", hex::encode([1u8; 32])))
        .unwrap();
    assert!(
        wrong
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r
                .get::<_, i64>(0))
            .is_err()
    );
}

#[test]
fn changes_while_detached_are_indexed_once_the_file_is_back() {
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    let path = search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    attach(&conn, &path, &KEY).unwrap();
    seed(&conn, "m1", "Kept");
    seed(&conn, "m2", "Removed while locked");
    for id in ["m1", "m2"] {
        thelemail_store::index::refresh(&conn, id).unwrap();
    }
    assert_eq!(sources(&conn), ["m1", "m2"]);

    detach(&conn).unwrap();
    assert!(!is_attached(&conn));
    seed(&conn, "m3", "Arrived while locked");
    thelemail_store::index::refresh(&conn, "m3").unwrap();
    conn.execute("DELETE FROM messages WHERE id = 'm2'", [])
        .unwrap();
    thelemail_store::index::refresh(&conn, "m2").unwrap();
    assert_eq!(dirty_count(&conn).unwrap(), 2);

    assert!(!attach(&conn, &path, &KEY).unwrap());
    while drain_dirty(&conn, 1).unwrap() > 0 {}
    assert_eq!(sources(&conn), ["m1", "m3"]);
    assert_eq!(dirty_count(&conn).unwrap(), 0);
}

#[test]
fn a_new_generation_indexes_the_whole_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    for id in ["m1", "m2", "m3"] {
        seed(&conn, id, "Subject");
    }
    let old = search_db_path(dir.path(), ACCOUNT, OLD_GENERATION).unwrap();
    attach(&conn, &old, &KEY).unwrap();
    drain_dirty(&conn, 100).unwrap();

    let path = search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    assert!(attach(&conn, &path, &[9; 32]).unwrap());
    assert_eq!(dirty_count(&conn).unwrap(), 3);
    drain_dirty(&conn, 100).unwrap();
    assert_eq!(sources(&conn), ["m1", "m2", "m3"]);

    let removed = remove_other_generations(path.parent().unwrap(), GENERATION).unwrap();
    assert!(removed >= 1);
    assert!(!old.exists());
    assert!(path.exists());
}

#[test]
fn a_file_under_the_wrong_key_is_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    seed(&conn, "m1", "Subject");
    let path = search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    attach(&conn, &path, &KEY).unwrap();
    drain_dirty(&conn, 100).unwrap();
    detach(&conn).unwrap();

    assert!(attach(&conn, &path, &[3; 32]).unwrap());
    assert_eq!(dirty_count(&conn).unwrap(), 1);
}

#[test]
fn deleting_a_message_drops_it_from_the_attached_index() {
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    let path = search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    attach(&conn, &path, &KEY).unwrap();
    for id in ["m1", "m2", "m3"] {
        seed(&conn, id, "Subject");
        thelemail_store::index::refresh(&conn, id).unwrap();
    }
    conn.execute("DELETE FROM messages WHERE id = 'm1'", [])
        .unwrap();
    thelemail_store::view::forget(&conn, "m2").unwrap();
    assert_eq!(sources(&conn), ["m3"]);
}

#[test]
fn a_hostile_generation_never_becomes_a_path() {
    let dir = tempfile::tempdir().unwrap();
    for hostile in ["../../etc", "", "NOT-A-UUID"] {
        assert!(search_db_path(dir.path(), ACCOUNT, hostile).is_err());
    }
}

fn body_coverage(conn: &Connection, id: &str) -> i64 {
    conn.query_row(
        "SELECT c.state FROM search_coverage c JOIN search_sources s ON s.id = c.source
         WHERE s.source_id = ?1 AND c.dimension = 2",
        [id],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn a_body_that_keeps_failing_settles_as_failed_and_retry_reopens_it() {
    use thelemail_search::types::coverage;
    use thelemail_store::body_failures::{retry_all, strike};
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    attach(
        &conn,
        &search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap(),
        &KEY,
    )
    .unwrap();
    seed(&conn, "m1", "Subject");
    thelemail_store::index::refresh(&conn, "m1").unwrap();
    assert_eq!(body_coverage(&conn, "m1"), coverage::PENDING);

    assert_eq!(strike(&conn, "m1", "gone").unwrap(), 1);
    assert_eq!(strike(&conn, "m1", "gone").unwrap(), 2);
    assert_eq!(body_coverage(&conn, "m1"), coverage::PENDING);
    assert_eq!(strike(&conn, "m1", "gone").unwrap(), 3);
    assert_eq!(body_coverage(&conn, "m1"), coverage::FAILED);

    assert_eq!(retry_all(&conn).unwrap(), ["m1"]);
    assert_eq!(body_coverage(&conn, "m1"), coverage::PENDING);
}

#[test]
fn a_body_that_arrives_after_failures_is_indexed_and_the_count_resets() {
    use thelemail_search::types::coverage;
    use thelemail_store::body_failures::{failures, settled, strike};
    let dir = tempfile::tempdir().unwrap();
    let conn = mirror(dir.path());
    attach(
        &conn,
        &search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap(),
        &KEY,
    )
    .unwrap();
    seed(&conn, "m1", "Subject");
    for _ in 0..3 {
        strike(&conn, "m1", "gone").unwrap();
    }
    let rowid: i64 = conn
        .query_row("SELECT rowid FROM messages WHERE id = 'm1'", [], |r| {
            r.get(0)
        })
        .unwrap();
    settled(&conn, rowid).unwrap();
    conn.execute(
        "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) VALUES (?1, ?2, '', 10, 't')",
        params![rowid, b"Content-Type: text/plain\r\n\r\nlock gates\r\n".to_vec()],
    )
    .unwrap();
    thelemail_store::index::refresh(&conn, "m1").unwrap();
    assert_eq!(body_coverage(&conn, "m1"), coverage::COMPLETE);
    assert_eq!(failures(&conn, "m1").unwrap(), None);
}
