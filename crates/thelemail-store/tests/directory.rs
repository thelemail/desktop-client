use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::directory::{IdentityMark, Pins, SeenRecord, seen, upsert_seen};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

fn pin(address: &str, version: u64, fingerprint: &str) -> SeenRecord {
    SeenRecord {
        address: address.into(),
        version,
        key_fingerprint: fingerprint.into(),
        account_id: Some("6f1c2a7e-3b9d-4c58-a1e0-9d2f4b7c8e15".into()),
        first_seen_at: 1_000,
        last_seen_at: 2_000,
        pq_key_fingerprint: None,
        identity: None,
    }
}

#[test]
fn a_pin_round_trips_and_is_replaced_in_place() {
    let conn = memory();
    assert_eq!(
        seen(&conn, Pins::Contacts, "nora@thelemail.test").expect("read"),
        None
    );
    upsert_seen(&conn, Pins::Contacts, &pin("nora@thelemail.test", 1, "aa")).expect("pin");
    let mut next = pin("nora@thelemail.test", 2, "bb");
    next.account_id = None;
    upsert_seen(&conn, Pins::Contacts, &next).expect("repin");
    assert_eq!(
        seen(&conn, Pins::Contacts, "nora@thelemail.test").expect("read"),
        Some(next)
    );
}

#[test]
fn a_pin_keeps_the_post_quantum_key_and_mail_identity() {
    let conn = memory();
    let mut record = pin("nora@thelemail.test", 4, "aa");
    record.pq_key_fingerprint = Some("dd".into());
    record.identity = Some(IdentityMark {
        epoch: 2,
        revision: 7,
    });
    upsert_seen(&conn, Pins::Contacts, &record).expect("pin");
    assert_eq!(
        seen(&conn, Pins::Contacts, "nora@thelemail.test").expect("read"),
        Some(record.clone())
    );
    let cleared = SeenRecord {
        pq_key_fingerprint: None,
        identity: None,
        ..record
    };
    upsert_seen(&conn, Pins::Contacts, &cleared).expect("repin");
    assert_eq!(
        seen(&conn, Pins::Contacts, "nora@thelemail.test").expect("read"),
        Some(cleared)
    );
}

#[test]
fn own_baselines_live_apart_from_contact_pins() {
    let conn = memory();
    upsert_seen(&conn, Pins::Own, &pin("me@thelemail.test", 3, "cc")).expect("baseline");
    assert_eq!(
        seen(&conn, Pins::Contacts, "me@thelemail.test").expect("read"),
        None
    );
    assert_eq!(
        seen(&conn, Pins::Own, "me@thelemail.test")
            .expect("read")
            .map(|r| r.version),
        Some(3)
    );
}

#[test]
fn pins_survive_reopening_the_encrypted_mirror() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("offline.db");
    let key = generate_db_key();
    {
        let conn = open_account_db(&path, &key, ACCOUNT).expect("open");
        upsert_seen(&conn, Pins::Contacts, &pin("nora@thelemail.test", 4, "dd")).expect("pin");
    }
    let raw = std::fs::read(&path).expect("file");
    assert!(!raw.windows(19).any(|w| w == b"nora@thelemail.test"));
    let conn = open_account_db(&path, &key, ACCOUNT).expect("reopen");
    assert_eq!(
        seen(&conn, Pins::Contacts, "nora@thelemail.test")
            .expect("read")
            .map(|r| r.key_fingerprint),
        Some("dd".into())
    );
}
