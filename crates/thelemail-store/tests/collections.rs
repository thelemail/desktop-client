use thelemail_store::collections::{CollectionRow, all, replace};

const AT: &str = "2026-12-01T12:00:00Z";

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

fn row(id: &str, parent: Option<&str>) -> CollectionRow {
    CollectionRow {
        id: id.to_owned(),
        kind: "folder".to_owned(),
        parent_id: parent.map(str::to_owned),
        position: 1536.5,
        rev: 7,
        sealed_meta: format!("sealed-{id}"),
    }
}

#[test]
fn a_snapshot_round_trips_and_replaces_the_last_one() {
    let conn = memory();
    assert!(all(&conn).expect("empty").is_empty());
    replace(&conn, &[row("b", Some("a")), row("a", None)], AT).expect("first");
    assert_eq!(
        all(&conn).expect("rows"),
        [row("a", None), row("b", Some("a"))]
    );
    replace(&conn, &[row("c", None)], AT).expect("second");
    assert_eq!(all(&conn).expect("rows"), [row("c", None)]);
}
