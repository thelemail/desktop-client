use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::head_mark::{advance, mark};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";

#[test]
fn an_older_head_never_replaces_a_newer_one() {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    assert_eq!(mark(&conn, ACCOUNT).expect("read"), None);
    advance(&conn, ACCOUNT, 3, "three").expect("save");
    advance(&conn, ACCOUNT, 2, "two").expect("older");
    advance(&conn, ACCOUNT, 3, "other").expect("same");
    assert_eq!(
        mark(&conn, ACCOUNT).expect("read").as_deref(),
        Some("three")
    );
    advance(&conn, ACCOUNT, 4, "four").expect("newer");
    assert_eq!(mark(&conn, ACCOUNT).expect("read").as_deref(), Some("four"));
}

#[test]
fn a_mark_survives_reopening_the_encrypted_mirror() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("offline.db");
    let key = generate_db_key();
    {
        let conn = open_account_db(&path, &key, ACCOUNT).expect("open");
        advance(&conn, ACCOUNT, 1, "one").expect("save");
    }
    let conn = open_account_db(&path, &key, ACCOUNT).expect("reopen");
    assert_eq!(mark(&conn, ACCOUNT).expect("read").as_deref(), Some("one"));
}
