use thelemail_store::pending_drafts::{PendingDraft, all, get, put, remove, settle};

fn memory() -> rusqlite::Connection {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    conn
}

fn draft(id: &str, revision: i64, at: i64) -> PendingDraft {
    PendingDraft {
        draft_id: id.to_owned(),
        doc: format!(r#"{{"subject":"rev {revision}"}}"#),
        files: None,
        changed: false,
        revision,
        updated_at: at,
    }
}

#[test]
fn a_newer_revision_replaces_the_stored_text_and_an_older_one_never_does() {
    let conn = memory();
    assert!(put(&conn, &draft("d1", 2, 10)).expect("first"));
    assert!(put(&conn, &draft("d1", 5, 20)).expect("newer"));
    assert!(!put(&conn, &draft("d1", 3, 30)).expect("older"));
    let stored = get(&conn, "d1").expect("get").expect("row");
    assert_eq!(stored.revision, 5);
    assert_eq!(stored.doc, r#"{"subject":"rev 5"}"#);
}

#[test]
fn a_save_clears_only_the_revision_it_carried() {
    let conn = memory();
    put(&conn, &draft("d1", 7, 10)).expect("put");
    assert!(!settle(&conn, "d1", 6).expect("stale save"));
    assert!(get(&conn, "d1").expect("get").is_some());
    assert!(settle(&conn, "d1", 7).expect("save"));
    assert!(get(&conn, "d1").expect("get").is_none());
}

#[test]
fn files_and_the_changed_flag_round_trip() {
    let conn = memory();
    let mut d = draft("d1", 1, 10);
    d.files = Some(r#"["/tmp/a.pdf"]"#.to_owned());
    d.changed = true;
    put(&conn, &d).expect("put");
    assert_eq!(get(&conn, "d1").expect("get"), Some(d));
}

#[test]
fn every_pending_draft_lists_newest_first_and_a_discard_removes_it() {
    let conn = memory();
    put(&conn, &draft("old", 1, 10)).expect("old");
    put(&conn, &draft("new", 1, 20)).expect("new");
    let ids: Vec<String> = all(&conn)
        .expect("all")
        .into_iter()
        .map(|d| d.draft_id)
        .collect();
    assert_eq!(ids, ["new", "old"]);
    remove(&conn, "new").expect("remove");
    assert_eq!(all(&conn).expect("all").len(), 1);
}
