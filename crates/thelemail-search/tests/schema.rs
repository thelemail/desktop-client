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

#[test]
fn an_index_from_before_sharing_gains_the_share_tables_and_keeps_its_rows() {
    let conn = Connection::open_in_memory().unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Fresh);
    assert!(tables(&conn).contains(&"search_artifacts".to_owned()));
    conn.execute_batch(
        "DROP TABLE search_artifacts;
         DROP TABLE search_held_claims;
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
fn an_unknown_version_is_rebuilt() {
    let conn = Connection::open_in_memory().unwrap();
    prepare(&conn).unwrap();
    conn.execute_batch("PRAGMA user_version = 1;").unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Incompatible);
    conn.execute_batch("PRAGMA user_version = 9;").unwrap();
    assert_eq!(prepare(&conn).unwrap(), Prepared::Incompatible);
}
