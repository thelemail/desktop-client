use thelemail_store::counts::{CountRow, all, replace};
use thelemail_store::db::{generate_db_key, open_account_db};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const AT: &str = "2026-11-30T20:00:00Z";

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

#[test]
fn a_snapshot_replaces_only_the_scopes_it_owns() {
    let conn = memory();
    replace(
        &conn,
        &["scheduled"],
        &[CountRow::new("scheduled", 3, 0)],
        AT,
    )
    .expect("scheduled");
    replace(
        &conn,
        &["inbox", "f:*"],
        &[
            CountRow::new("f:a", 4, 2),
            CountRow::new("f:b", 1, 1),
            CountRow::new("inbox", 0, 5),
        ],
        AT,
    )
    .expect("first");
    replace(
        &conn,
        &["inbox", "f:*"],
        &[CountRow::new("f:b", 2, 2), CountRow::new("inbox", 0, 6)],
        AT,
    )
    .expect("second");
    assert_eq!(
        all(&conn).expect("read"),
        vec![
            CountRow::new("f:b", 2, 2),
            CountRow::new("inbox", 0, 6),
            CountRow::new("scheduled", 3, 0),
        ]
    );
}

#[test]
fn a_count_beyond_sqlite_integers_is_refused_whole() {
    let conn = memory();
    replace(&conn, &["inbox"], &[CountRow::new("inbox", 0, 1)], AT).expect("seed");
    assert!(
        replace(
            &conn,
            &["inbox"],
            &[CountRow::new("inbox", u64::MAX, 0)],
            AT
        )
        .is_err()
    );
    assert_eq!(
        all(&conn).expect("read"),
        vec![CountRow::new("inbox", 0, 1)]
    );
}

#[test]
fn counts_survive_reopening_the_encrypted_mirror() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("offline.db");
    let key = generate_db_key();
    {
        let conn = open_account_db(&path, &key, ACCOUNT).expect("open");
        replace(&conn, &["starred"], &[CountRow::new("starred", 9, 0)], AT).expect("save");
    }
    let conn = open_account_db(&path, &key, ACCOUNT).expect("reopen");
    assert_eq!(
        all(&conn).expect("read"),
        vec![CountRow::new("starred", 9, 0)]
    );
}
