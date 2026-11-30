use rusqlite::{Connection, params};
use thelemail_store::migrations::migrate;
use thelemail_store::view::{
    MirrorView, StateUpdate, ViewScope, apply_labels, apply_state, forget, list_view,
};

fn db() -> Connection {
    let conn = Connection::open_in_memory().expect("db");
    migrate(&conn).expect("migrate");
    conn
}

struct Msg<'a> {
    id: &'a str,
    direction: &'a str,
    state: &'a str,
    stored_at: &'a str,
    read: bool,
    starred: bool,
    attachments: i64,
    root: Option<&'a str>,
    folder: Option<&'a str>,
    labels: &'a [&'a str],
}

impl<'a> Msg<'a> {
    fn new(id: &'a str, state: &'a str, stored_at: &'a str) -> Self {
        Self {
            id,
            direction: "received",
            state,
            stored_at,
            read: true,
            starred: false,
            attachments: 0,
            root: None,
            folder: None,
            labels: &[],
        }
    }

    fn insert(&self, conn: &Connection) {
        conn.execute(
            "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, \
             sender_display, sender_address, snippet, read, starred, attachment_count, \
             thread_root_id, folder_id, labels_json, synced_at) \
             VALUES (?1,?2,?3,?4,?1,'','','',?5,?6,?7,?8,?9,?10,'2026-08-31T10:00:00Z')",
            params![
                self.id,
                self.direction,
                self.state,
                self.stored_at,
                self.read as i64,
                self.starred as i64,
                self.attachments,
                self.root,
                self.folder,
                serde_json::to_string(self.labels).expect("labels"),
            ],
        )
        .expect("insert");
    }
}

fn view(scope: ViewScope, threaded: bool) -> MirrorView {
    MirrorView {
        scope,
        direction: None,
        starred: false,
        unread: false,
        attach: false,
        labels: Vec::new(),
        oldest: false,
        threaded,
    }
}

fn ids(conn: &Connection, view: &MirrorView) -> Vec<String> {
    list_view(conn, view, 50)
        .expect("list")
        .into_iter()
        .map(|r| r.row.id)
        .collect()
}

fn inbox() -> ViewScope {
    ViewScope::State("inbox".into())
}

#[test]
fn a_thread_surfaces_its_latest_member_with_thread_aggregates() {
    let conn = db();
    Msg {
        read: false,
        labels: &["l1"],
        ..Msg::new("a1", "inbox", "2026-08-01T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        direction: "sent",
        root: Some("a1"),
        attachments: 2,
        labels: &["l1", "l2"],
        ..Msg::new("a2", "inbox", "2026-08-02T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        root: Some("a1"),
        read: false,
        ..Msg::new("a3", "trash", "2026-08-03T10:00:00Z")
    }
    .insert(&conn);
    Msg::new("b1", "inbox", "2026-08-01T12:00:00Z").insert(&conn);

    let rows = list_view(&conn, &view(inbox(), true), 50).expect("list");
    assert_eq!(
        rows.iter().map(|r| r.row.id.as_str()).collect::<Vec<_>>(),
        ["a2", "b1"]
    );
    let thread = rows[0].thread.as_ref().expect("aggregate");
    assert_eq!(thread.key, "a1");
    assert_eq!(thread.message_count, 2);
    assert_eq!(thread.unread_count, 1);
    assert!(thread.has_attachments);
    assert_eq!(thread.label_counts.get("l1"), Some(&2));
    assert_eq!(thread.label_counts.get("l2"), Some(&1));
}

#[test]
fn the_trash_view_counts_trashed_members_too() {
    let conn = db();
    Msg::new("a1", "trash", "2026-08-01T10:00:00Z").insert(&conn);
    Msg {
        root: Some("a1"),
        ..Msg::new("a2", "trash", "2026-08-02T10:00:00Z")
    }
    .insert(&conn);
    let rows = list_view(&conn, &view(ViewScope::State("trash".into()), true), 50).expect("list");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].thread.as_ref().expect("agg").message_count, 2);
}

#[test]
fn sent_is_direction_sent_in_the_inbox_state() {
    let conn = db();
    Msg {
        direction: "sent",
        ..Msg::new("s1", "inbox", "2026-08-01T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        direction: "sent",
        ..Msg::new("s2", "archive", "2026-08-02T10:00:00Z")
    }
    .insert(&conn);
    Msg::new("r1", "inbox", "2026-08-03T10:00:00Z").insert(&conn);
    let sent = MirrorView {
        direction: Some("sent".into()),
        ..view(inbox(), false)
    };
    assert_eq!(ids(&conn, &sent), ["s1"]);
}

#[test]
fn oldest_sort_reverses_the_order() {
    let conn = db();
    Msg::new("a", "archive", "2026-08-01T10:00:00Z").insert(&conn);
    Msg::new("b", "archive", "2026-08-02T10:00:00Z").insert(&conn);
    let archive = ViewScope::State("archive".into());
    assert_eq!(ids(&conn, &view(archive.clone(), true)), ["b", "a"]);
    let oldest = MirrorView {
        oldest: true,
        ..view(archive, true)
    };
    assert_eq!(ids(&conn, &oldest), ["a", "b"]);
}

#[test]
fn starred_leaves_out_trash_and_spam() {
    let conn = db();
    for (id, state) in [
        ("i", "inbox"),
        ("t", "trash"),
        ("s", "spam"),
        ("f", "folder"),
    ] {
        Msg {
            starred: true,
            folder: (state == "folder").then_some("f1"),
            ..Msg::new(id, state, "2026-08-01T10:00:00Z")
        }
        .insert(&conn);
    }
    Msg::new("plain", "inbox", "2026-08-02T10:00:00Z").insert(&conn);
    let mut got = ids(&conn, &view(ViewScope::Starred, true));
    got.sort();
    assert_eq!(got, ["f", "i"]);
}

#[test]
fn a_label_view_holds_any_of_its_labels_outside_trash_and_spam() {
    let conn = db();
    Msg {
        labels: &["l1"],
        ..Msg::new("a", "archive", "2026-08-01T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        labels: &["l2"],
        ..Msg::new("b", "inbox", "2026-08-02T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        labels: &["l1"],
        ..Msg::new("c", "trash", "2026-08-03T10:00:00Z")
    }
    .insert(&conn);
    Msg::new("d", "inbox", "2026-08-04T10:00:00Z").insert(&conn);
    let labels = view(ViewScope::Labels(vec!["l1".into(), "l2".into()]), true);
    assert_eq!(ids(&conn, &labels), ["b", "a"]);
}

#[test]
fn a_folder_view_covers_every_folder_it_is_given() {
    let conn = db();
    for (id, folder) in [("a", "f1"), ("b", "f2"), ("c", "f3")] {
        Msg {
            folder: Some(folder),
            ..Msg::new(id, "folder", "2026-08-01T10:00:00Z")
        }
        .insert(&conn);
    }
    let mut got = ids(
        &conn,
        &view(ViewScope::Folders(vec!["f1".into(), "f2".into()]), true),
    );
    got.sort();
    assert_eq!(got, ["a", "b"]);
}

#[test]
fn filters_narrow_the_view() {
    let conn = db();
    Msg {
        read: false,
        ..Msg::new("unread", "inbox", "2026-08-01T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        starred: true,
        ..Msg::new("starred", "inbox", "2026-08-02T10:00:00Z")
    }
    .insert(&conn);
    Msg {
        attachments: 1,
        labels: &["l9"],
        ..Msg::new("attached", "inbox", "2026-08-03T10:00:00Z")
    }
    .insert(&conn);
    let base = view(inbox(), true);
    let only = |v: MirrorView| ids(&conn, &v);
    assert_eq!(
        only(MirrorView {
            unread: true,
            ..base.clone()
        }),
        ["unread"]
    );
    assert_eq!(
        only(MirrorView {
            starred: true,
            ..base.clone()
        }),
        ["starred"]
    );
    assert_eq!(
        only(MirrorView {
            attach: true,
            ..base.clone()
        }),
        ["attached"]
    );
    assert_eq!(
        only(MirrorView {
            labels: vec!["l9".into()],
            ..base
        }),
        ["attached"]
    );
}

#[test]
fn deleted_rows_never_list() {
    let conn = db();
    Msg::new("a", "inbox", "2026-08-01T10:00:00Z").insert(&conn);
    forget(&conn, "a").expect("forget");
    assert!(ids(&conn, &view(inbox(), true)).is_empty());
}

#[test]
fn a_confirmed_state_moves_the_row_and_skips_dirty_rows() {
    let conn = db();
    Msg::new("a", "inbox", "2026-08-01T10:00:00Z").insert(&conn);
    Msg::new("b", "inbox", "2026-08-01T11:00:00Z").insert(&conn);
    conn.execute("UPDATE messages SET dirty = 1 WHERE id = 'b'", [])
        .expect("dirty");
    let state = |id: &str| StateUpdate {
        id: id.into(),
        mailbox_state: "folder".into(),
        folder_id: Some("f1".into()),
        returns_to_archive: false,
        starred: true,
        read: false,
        snoozed_until: None,
    };
    assert!(apply_state(&conn, &state("a")).expect("apply"));
    assert!(!apply_state(&conn, &state("b")).expect("apply"));
    assert!(apply_labels(&conn, "a", &["l1".into()]).expect("labels"));
    let folder = view(ViewScope::Folders(vec!["f1".into()]), false);
    let rows = list_view(&conn, &folder, 50).expect("list");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].row.starred);
    assert!(!rows[0].row.read);
    assert_eq!(rows[0].row.labels_json, r#"["l1"]"#);
}
