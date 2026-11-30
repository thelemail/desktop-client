use rusqlite::params;
use thelemail_store::list::{get_message, list_mailbox};
use thelemail_store::trust::{StoredVerdict, put_tier, put_verdict, sender_messages, untiered};

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

fn message(conn: &rusqlite::Connection, id: &str, direction: &str, sender: &str, body: bool) {
    conn.execute(
        "INSERT INTO messages (id, direction, mailbox_state, stored_at, sender_address, synced_at) \
         VALUES (?1, ?2, 'inbox', ?3, ?4, 't')",
        params![
            id,
            direction,
            format!("2026-11-2{}T10:00:00Z", id.len()),
            sender
        ],
    )
    .expect("message");
    if body {
        conn.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             VALUES (?1, CAST('From: x' AS BLOB), '', 7, 't')",
            [conn.last_insert_rowid()],
        )
        .expect("body");
    }
}

fn verdict() -> StoredVerdict {
    StoredVerdict {
        state: "valid".into(),
        key_fingerprint_hex: Some("aa".repeat(32)),
        signed_at_millis: Some(1_790_000_000_000),
        previous_key_retired_at_millis: Some(1_791_000_000_000),
    }
}

#[test]
fn a_verdict_round_trips_and_clears_the_tier() {
    let conn = memory();
    message(&conn, "m1", "received", "ada@thelemail.test", true);
    put_tier(&conn, "m1", Some("verified"), 5).expect("tier");
    put_verdict(&conn, "m1", Some(&verdict())).expect("verdict");
    let got = get_message(&conn, "m1", "t").expect("read").expect("row");
    assert_eq!(got.signature_verdict, Some(verdict()));
    assert_eq!(got.trust_tier, None);

    put_verdict(&conn, "m1", None).expect("clear");
    let got = get_message(&conn, "m1", "t").expect("read").expect("row");
    assert_eq!(got.signature_verdict, None);
}

#[test]
fn list_rows_carry_the_derived_tier_and_none_until_derived() {
    let conn = memory();
    message(&conn, "m1", "received", "ada@thelemail.test", true);
    message(&conn, "m22", "received", "ada@thelemail.test", true);
    put_tier(&conn, "m1", Some("encrypted"), 9).expect("tier");
    let rows = list_mailbox(&conn, "inbox", None, None, 10).expect("list");
    let tiers: Vec<_> = rows
        .iter()
        .map(|r| (r.id.as_str(), r.trust_tier.as_deref()))
        .collect();
    assert_eq!(tiers, vec![("m22", None), ("m1", Some("encrypted"))]);
}

#[test]
fn sender_and_untiered_lookups_skip_sent_mail() {
    let conn = memory();
    message(&conn, "m1", "received", "Ada@Thelemail.test ", true);
    message(&conn, "m22", "sent", "ada@thelemail.test", true);
    message(&conn, "m333", "received", "ada@thelemail.test", false);
    message(&conn, "m4444", "received", "ines@thelemail.test", true);
    put_tier(&conn, "m4444", Some("none"), 1).expect("tier");

    assert_eq!(
        sender_messages(&conn, "ada@thelemail.test").expect("sender"),
        vec!["m333".to_owned(), "m1".to_owned()]
    );
    assert_eq!(
        untiered(&conn, 10).expect("untiered"),
        vec!["m1".to_owned()]
    );
}

#[test]
fn the_trust_migration_resyncs_so_domain_auth_backfills() {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    for migration in thelemail_store::migrations::MIGRATIONS
        .iter()
        .filter(|m| m.version <= 10)
    {
        let tx = conn.unchecked_transaction().expect("tx");
        (migration.up)(&tx).expect("migration");
        tx.pragma_update(None, "user_version", migration.version)
            .expect("user_version");
        tx.commit().expect("commit");
    }
    conn.execute(
        "INSERT INTO sync_state (scope, cursor) VALUES ('inbox', 'c-9')",
        [],
    )
    .expect("seed");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    let cursor: Option<String> = conn
        .query_row(
            "SELECT cursor FROM sync_state WHERE scope = 'inbox'",
            [],
            |r| r.get(0),
        )
        .expect("cursor");
    assert_eq!(cursor, None);
}
