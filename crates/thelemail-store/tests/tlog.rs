use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::tlog::{LogState, put_state, state};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const ORIGIN: &str = "thelemail.com/keys";

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

fn at(size: u64, fill: u8) -> LogState {
    LogState {
        origin: ORIGIN.into(),
        tree_size: size,
        root_hash: vec![fill; 32],
        updated_at: 1_790_856_000_000,
    }
}

#[test]
fn state_is_one_row_per_origin_replaced_in_place() {
    let conn = memory();
    assert_eq!(state(&conn, ORIGIN).expect("read"), None);
    put_state(&conn, &at(4, 1)).expect("save");
    put_state(&conn, &at(6, 2)).expect("advance");
    assert_eq!(state(&conn, ORIGIN).expect("read"), Some(at(6, 2)));
    assert_eq!(state(&conn, "other.example/log").expect("read"), None);
}

#[test]
fn a_size_beyond_sqlite_integers_is_refused() {
    let conn = memory();
    assert!(put_state(&conn, &at(u64::MAX, 1)).is_err());
    assert_eq!(state(&conn, ORIGIN).expect("read"), None);
}

#[test]
fn state_survives_reopening_the_encrypted_mirror() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("offline.db");
    let key = generate_db_key();
    {
        let conn = open_account_db(&path, &key, ACCOUNT).expect("open");
        put_state(&conn, &at(9, 7)).expect("save");
    }
    let conn = open_account_db(&path, &key, ACCOUNT).expect("reopen");
    assert_eq!(state(&conn, ORIGIN).expect("read"), Some(at(9, 7)));
}
