use std::time::Duration;

use super::*;
use crate::api::drafts as draft_api;
use crate::mailbox::row::ReplyRef;
use crate::stub::{ACCOUNT, Stub, json};

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

#[test]
fn a_draft_page_parses_with_and_without_a_cursor() {
    let page: DraftPage = serde_json::from_str(
        r#"{"items":[{"id":"d1","updatedAt":"2026-11-30T10:00:00Z","encryptedPreview":"AAAA","previewKeyFingerprint":"FP","attachmentCount":2,"schemaVersion":1}],"nextCursor":"next"}"#,
    )
    .expect("page");
    assert_eq!(page.items[0].attachment_count, 2);
    assert_eq!(page.next_cursor.as_deref(), Some("next"));
    let last: DraftPage = serde_json::from_str(r#"{"items":[]}"#).expect("last");
    assert_eq!(last.next_cursor, None);
}

#[tokio::test]
async fn drafts_ask_for_the_first_page_and_escape_a_cursor() {
    let stub = Stub::start(|_, _| json("200 OK", r#"{"items":[]}"#)).await;
    let core = core_with(&stub).await;
    draft_api::list(core.api(), ACCOUNT, None)
        .await
        .expect("first");
    draft_api::list(core.api(), ACCOUNT, Some("a b/c"))
        .await
        .expect("next");
    let paths: Vec<_> = stub.requests().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths,
        ["/v1/drafts?limit=50", "/v1/drafts?limit=50&cursor=a+b%2Fc"]
    );
}

#[tokio::test]
async fn a_hint_before_anything_asked_for_drafts_loads_nothing() {
    let stub = Stub::start(|_, _| json("200 OK", r#"{"items":[]}"#)).await;
    let core = core_with(&stub).await;
    refresh(&core, ACCOUNT);
    tokio::task::yield_now().await;
    assert!(stub.requests().is_empty());
    load(&core, ACCOUNT).await;
    assert_eq!(
        core.drafts().get(ACCOUNT),
        Resource::Loaded(DraftList::default())
    );
}

fn doc(subject: &str) -> doc::DraftDoc {
    doc::DraftDoc {
        v: doc::DRAFT_DOC_VERSION,
        from: doc::DraftFrom {
            email: "ada@thelemail.test".into(),
            name: "Ada".into(),
        },
        to: vec![doc::DraftRecipient {
            name: None,
            address: "bo@thelemail.test".into(),
        }],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: subject.into(),
        body_html: "<p>Hi</p>".into(),
        body_text: "Hi".into(),
        in_reply_to_message_id: None,
        in_reply_to_header: None,
        references: None,
        reply: None,
        attachments: Vec::new(),
    }
}

fn local(id: &str, subject: &str, revision: i64) -> pending::Local {
    pending::Local {
        draft_id: id.into(),
        doc: doc(subject),
        files: None,
        changed: false,
        revision,
    }
}

fn row(id: &str, local: bool) -> DraftRow {
    DraftRow {
        id: id.into(),
        updated_at: String::new(),
        epoch_ms: 0,
        subject: id.into(),
        snippet: String::new(),
        to: String::new(),
        attachment_count: 0,
        unreadable: false,
        local,
        reply: None,
    }
}

#[test]
fn a_reply_draft_is_found_by_its_message_and_kind() {
    let reply = |mode: &str| ReplyRef {
        source: "m1".into(),
        mode: mode.into(),
    };
    let mut answer = row("a", false);
    answer.reply = Some(reply("all"));
    let mut onward = row("f", false);
    onward.reply = Some(reply("forward"));
    assert!(answer.replies_to("m1", false));
    assert!(!answer.replies_to("m1", true));
    assert!(!answer.replies_to("m2", false));
    assert!(onward.replies_to("m1", true));
    assert!(!onward.replies_to("m1", false));
    assert!(!row("plain", false).replies_to("m1", false));
}

#[test]
fn unsaved_copies_lead_the_list_and_hide_their_server_rows() {
    let removed: HashSet<String> = ["gone".to_owned()].into();
    let merged = merge_rows(
        vec![row("a", false), row("b", false), row("gone", false)],
        vec![row("b", true), row("c", true)],
        &removed,
    );
    let shape: Vec<(&str, bool)> = merged.iter().map(|r| (r.id.as_str(), r.local)).collect();
    assert_eq!(shape, [("b", true), ("c", true), ("a", false)]);
}

const EMPTY: &str = r#"{"items":[]}"#;

#[tokio::test]
async fn a_copy_left_by_a_crash_is_saved_when_drafts_load() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("PUT", "/v1/drafts/d-1") => reply(
            "200 OK",
            r#"{"id":"d-1","updatedAt":"2026-12-02T10:00:00Z","attachmentCount":0}"#,
        ),
        ("GET", "/v1/drafts?limit=50") => reply("200 OK", EMPTY),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    assert!(pending::keep(&core, &account, &local("d-1", "Typed before the crash", 5)).unwrap());

    load(&core, &account).await;

    let put = stub
        .requests()
        .into_iter()
        .find(|s| s.method == "PUT")
        .expect("saved to the server");
    assert_eq!(put.path, "/v1/drafts/d-1");
    assert!(pending::all(&core, &account).is_empty());
    let rows = core
        .drafts()
        .get(&account)
        .data()
        .cloned()
        .expect("list")
        .rows;
    assert!(rows.is_empty());
}

#[tokio::test]
async fn a_copy_the_server_refuses_stays_local_and_listed() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("PUT", _) => error("503 Service Unavailable", "unavailable"),
        ("GET", "/v1/drafts?limit=50") => reply("200 OK", EMPTY),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    pending::keep(&core, &account, &local("d-1", "Offline text", 5)).unwrap();

    load(&core, &account).await;

    assert!(stub.requests().iter().any(|s| s.method == "PUT"));
    assert_eq!(pending::all(&core, &account).len(), 1);
    let rows = core
        .drafts()
        .get(&account)
        .data()
        .cloned()
        .expect("list")
        .rows;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].local);
    assert_eq!(rows[0].subject, "Offline text");
}

#[tokio::test]
async fn a_draft_open_in_compose_is_left_to_its_window() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match seen.method.as_str() {
        "GET" => reply("200 OK", EMPTY),
        _ => error("500 Internal Server Error", "boom"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    pending::keep(&core, &account, &local("d-1", "Still typing", 5)).unwrap();
    core.drafts().claim(&account, "d-1");

    load(&core, &account).await;

    assert!(stub.requests().iter().all(|s| s.method == "GET"));
    core.drafts().release(&account, "d-1");
    assert!(!core.drafts().is_open(&account, "d-1"));
}

#[tokio::test]
async fn a_write_that_lands_after_a_discard_is_not_brought_back() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match seen.method.as_str() {
        "GET" => reply("200 OK", EMPTY),
        "DELETE" => crate::stub::no_content(),
        _ => error("500 Internal Server Error", "boom"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    discard(&core, &account, "d-1").await.expect("discarded");
    pending::keep(&core, &account, &local("d-1", "Late write", 5)).unwrap();

    load(&core, &account).await;

    assert!(pending::all(&core, &account).is_empty());
    assert!(stub.requests().iter().all(|s| s.method != "PUT"));
}

#[tokio::test]
async fn an_older_save_never_clears_newer_local_text() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (_stub, core, account) = rig(|seen, _| match seen.method.as_str() {
        "PUT" => reply(
            "200 OK",
            r#"{"id":"d-1","updatedAt":"2026-12-02T10:00:00Z","attachmentCount":0}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let older = local("d-1", "First", 5);
    pending::keep(&core, &account, &older).unwrap();
    pending::keep(&core, &account, &local("d-1", "Second", 6)).unwrap();
    assert!(!pending::keep(&core, &account, &local("d-1", "Late write", 4)).unwrap());

    pending::persist(&core, &account, &older, &doc::Bundle::Keep(Vec::new()))
        .await
        .expect("saved");

    let left = pending::all(&core, &account);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].doc.subject, "Second");
}

#[tokio::test]
async fn a_discard_drops_the_row_at_once_and_brings_it_back_if_the_server_refuses() {
    use crate::directory::tests::{rig, unlock};
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("DELETE", "/v1/drafts/keep-me") => error("500 Internal Server Error", "boom"),
        ("DELETE", _) => crate::stub::no_content(),
        ("GET", "/v1/drafts?limit=50") => reply(
            "200 OK",
            r#"{"items":[{"id":"keep-me","updatedAt":"2026-12-02T10:00:00Z","encryptedPreview":"AAAA","attachmentCount":0,"schemaVersion":1}]}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    pending::keep(&core, &account, &local("gone", "Bye", 5)).unwrap();
    load(&core, &account).await;
    let ids = |core: &Arc<Core>| -> Vec<String> {
        core.drafts()
            .get(&account)
            .data()
            .map(|l| l.rows.iter().map(|r| r.id.clone()).collect())
            .unwrap_or_default()
    };
    assert_eq!(ids(&core), ["gone", "keep-me"]);

    discard(&core, &account, "gone").await.expect("discarded");
    assert_eq!(ids(&core), ["keep-me"]);
    assert!(pending::all(&core, &account).is_empty());

    assert!(discard(&core, &account, "keep-me").await.is_err());
    for _ in 0..50 {
        if ids(&core) == ["keep-me"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(ids(&core), ["keep-me"]);
    assert!(
        stub.requests()
            .iter()
            .any(|s| s.method == "DELETE" && s.path == "/v1/drafts/gone")
    );
}

#[tokio::test]
async fn reopening_prefers_the_newer_local_copy_even_when_the_server_never_saw_it() {
    use crate::directory::tests::{rig, unlock};
    use crate::stub::error;

    let (_stub, core, account) = rig(|_, _| error("404 Not Found", "not_found")).await;
    unlock(&core, &account);
    assert!(matches!(
        pending::reopen(&core, &account, "d-1").await,
        Err(doc::DraftError::Api(_))
    ));
    pending::keep(&core, &account, &local("d-1", "Only on this Mac", 5)).unwrap();
    let back = pending::reopen(&core, &account, "d-1")
        .await
        .expect("reopened");
    assert!(back.unsaved);
    assert_eq!(back.doc.subject, "Only on this Mac");
    assert_eq!(back.files, pending::Files::None);
}

#[test]
fn files_not_kept_on_disk_come_back_from_the_server_save_with_its_own_list() {
    let meta = |name: &str| doc::DraftAttachmentMeta {
        filename: name.into(),
        mime: "application/octet-stream".into(),
        size: 3,
        disposition: "attachment".into(),
        content_id: None,
        offset: 0,
        length: 3,
    };
    let pointer = crate::api::messages::BlobPointer {
        path: "/v1/drafts/d-1/attachments".into(),
        size_bytes: 3,
        sha256: None,
        key_fingerprint: None,
    };
    let mut server = doc("Forwarded");
    server.attachments = vec![meta("survey.bin"), meta("notes.pdf")];
    let mut mine = doc("Forwarded");
    assert_eq!(
        pending::adopt_server_files(
            &mut mine,
            Some(doc::Opened {
                doc: server.clone(),
                bundle: Some(pointer.clone()),
            }),
        ),
        Some(pointer)
    );
    assert_eq!(mine.attachments, server.attachments);

    let mut offline = doc("Forwarded");
    offline.attachments = vec![meta("plan.txt")];
    assert_eq!(pending::adopt_server_files(&mut offline, None), None);
    assert_eq!(offline.attachments, vec![meta("plan.txt")]);
}

#[tokio::test]
async fn changed_files_that_are_still_on_disk_come_back_unsaved() {
    use crate::directory::tests::{rig, unlock};
    use crate::stub::error;

    let (_stub, core, account) = rig(|_, _| error("404 Not Found", "not_found")).await;
    unlock(&core, &account);
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("plan.txt");
    std::fs::write(&path, b"plan").expect("write");
    let mut draft = local("d-1", "With a file", 5);
    draft.changed = true;
    draft.files = Some(vec![pending::LocalFile {
        path: path.clone(),
        name: "plan.txt".into(),
    }]);
    pending::keep(&core, &account, &draft).unwrap();
    let back = pending::reopen(&core, &account, "d-1")
        .await
        .expect("reopened");
    let pending::Files::Unsaved { files, sources } = back.files else {
        panic!("files not reread")
    };
    assert_eq!(files[0].path, path);
    assert_eq!(sources[0].bytes.as_slice(), b"plan");
    assert_eq!(sources[0].content_type, "text/plain");
    std::fs::remove_file(&path).expect("remove");
    assert!(matches!(
        pending::bundle_for(&draft).await,
        doc::Bundle::Keep(_)
    ));
}

const SEALED: &str = r#"{"items":[{"id":"d1","updatedAt":"2026-11-30T10:00:00Z","encryptedPreview":"AAAA","attachmentCount":0,"schemaVersion":1}]}"#;
const LIST_PATH: &str = "/v1/drafts?limit=50";

async fn hits_reach(stub: &Stub, path: &str, n: usize) -> usize {
    for _ in 0..200 {
        if stub.hits(path) >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stub.hits(path)
}

#[tokio::test]
async fn drafts_that_could_not_open_load_again_after_the_account_keys_change() {
    let stub = Stub::start(|_, _| json("200 OK", SEALED)).await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    assert!(core.drafts().get(ACCOUNT).data().expect("list").rows[0].unreadable);
    reopen(&core, ACCOUNT);
    assert_eq!(hits_reach(&stub, LIST_PATH, 2).await, 2);
}

#[tokio::test]
async fn readable_drafts_do_not_load_again_after_the_account_keys_change() {
    let stub = Stub::start(|_, _| json("200 OK", EMPTY)).await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    reopen(&core, ACCOUNT);
    assert_eq!(hits_reach(&stub, LIST_PATH, 2).await, 1);
}
