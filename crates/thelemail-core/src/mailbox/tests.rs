use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json as j};
use tokio::sync::oneshot;

use super::*;
use crate::api::messages::Sort;
use crate::stub::{ACCOUNT, Reply, Seen, Stub, error, json, no_content, refreshed};

enum Step {
    Now(String),
    Gate(oneshot::Receiver<String>),
}

type Route = (String, String, VecDeque<Step>);

#[derive(Clone, Default)]
struct Script {
    steps: Arc<Mutex<Vec<Route>>>,
}

impl Script {
    fn on(&self, method: &str, prefix: &str, reply: String) -> &Self {
        self.push(method, prefix, Step::Now(reply));
        self
    }

    fn gate(&self, method: &str, prefix: &str) -> oneshot::Sender<String> {
        let (tx, rx) = oneshot::channel();
        self.push(method, prefix, Step::Gate(rx));
        tx
    }

    fn push(&self, method: &str, prefix: &str, step: Step) {
        let mut steps = self.steps.lock().expect("script");
        match steps
            .iter_mut()
            .find(|(m, p, _)| m == method && p == prefix)
        {
            Some((_, _, queue)) => queue.push_back(step),
            None => steps.push((method.to_owned(), prefix.to_owned(), VecDeque::from([step]))),
        }
    }

    fn reply(&self, seen: &Seen) -> Reply {
        let step = {
            let mut steps = self.steps.lock().expect("script");
            steps
                .iter_mut()
                .filter(|(m, p, _)| *m == seen.method && seen.path.starts_with(p.as_str()))
                .max_by_key(|(_, p, _)| p.len())
                .and_then(|(_, _, queue)| queue.pop_front())
        };
        Box::pin(async move {
            match step {
                Some(Step::Now(reply)) => reply,
                Some(Step::Gate(rx)) => rx
                    .await
                    .unwrap_or_else(|_| error("500 Internal Server Error", "gone")),
                None => error("500 Internal Server Error", "unscripted"),
            }
        })
    }
}

struct Rig {
    stub: Stub,
    core: Arc<Core>,
    script: Script,
    search_dir: Option<tempfile::TempDir>,
}

impl Rig {
    async fn new() -> Self {
        let script = Script::default();
        let routes = script.clone();
        let stub = Stub::start_async(move |seen, _| routes.reply(seen)).await;
        let core = Arc::new(Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth()
            .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
        Self {
            stub,
            core,
            script,
            search_dir: None,
        }
    }

    fn with_mirror(mut self) -> Self {
        let conn = rusqlite::Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        let dir = tempfile::tempdir().expect("search dir");
        thelemail_store::search_db::attach(&conn, &dir.path().join("search.db"), &[5; 32])
            .expect("attach search");
        self.search_dir = Some(dir);
        self.core
            .mirror()
            .adopt_connection(ACCOUNT, conn)
            .expect("adopt");
        self
    }

    fn mirror_row(&self, id: &str, state: &str, stored_at: &str) {
        self.core
            .mirror()
            .with_conn(ACCOUNT, |conn| {
                conn.execute(
                    "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, \
                     sender_display, sender_address, snippet, read, synced_at) \
                     VALUES (?1,'received',?2,?3,?1,'','','',1,'2026-08-31T10:00:00Z')",
                    rusqlite::params![id, state, stored_at],
                )
                .map(drop)
                .map_err(|e| e.to_string())
            })
            .expect("mirror row");
    }

    fn mirror_sql(&self, sql: &str) {
        self.core
            .mirror()
            .with_conn(ACCOUNT, |conn| {
                conn.execute_batch(sql).map_err(|e| e.to_string())
            })
            .expect("mirror sql");
    }

    fn snap(&self, query: &ViewQuery) -> StreamSnapshot {
        self.core.mailbox().snapshot(ACCOUNT, query)
    }

    fn ids(&self, query: &ViewQuery) -> Vec<String> {
        self.snap(query).rows.iter().map(|r| r.id.clone()).collect()
    }

    fn hits(&self, prefix: &str) -> usize {
        self.stub
            .requests()
            .iter()
            .filter(|s| s.path.starts_with(prefix))
            .count()
    }

    async fn until(&self, what: &str, f: impl Fn(&Self) -> bool) {
        for _ in 0..400 {
            if f(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("timed out waiting for {what}");
    }
}

fn sent() -> ViewQuery {
    ViewQuery::of(MailFolder::System(SystemFolder::Sent))
}

fn inbox() -> ViewQuery {
    ViewQuery::of(MailFolder::INBOX)
}

fn trash() -> ViewQuery {
    ViewQuery::of(MailFolder::System(SystemFolder::Trash))
}

fn item(id: &str, stored_at: &str, extra: Value) -> Value {
    let mut base = j!({
        "id": id,
        "direction": "sent",
        "mailboxState": "inbox",
        "storedAt": stored_at,
        "read": true,
        "starred": false,
        "returnsToArchive": false,
    });
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            base.insert(k.clone(), v.clone());
        }
    }
    base
}

fn row(id: &str) -> Value {
    item(id, "2026-08-20T12:00:00Z", j!({}))
}

fn page(items: &[Value], cursor: Option<&str>) -> String {
    json(
        "200 OK",
        &j!({"items": items, "nextCursor": cursor}).to_string(),
    )
}

fn threads(items: &[(Value, u64, u64)], cursor: Option<&str>) -> String {
    let items: Vec<Value> = items
        .iter()
        .map(|(latest, count, unread)| {
            j!({
                "threadKey": latest["threadRootId"].as_str().unwrap_or(latest["id"].as_str().unwrap_or_default()),
                "latest": latest,
                "messageCount": count,
                "unreadCount": unread,
                "hasAttachments": false,
                "starred": false,
                "labelCounts": {}
            })
        })
        .collect();
    json(
        "200 OK",
        &j!({"items": items, "nextCursor": cursor}).to_string(),
    )
}

fn state(id: &str, mailbox: &str, extra: Value) -> String {
    let mut base = j!({
        "id": id,
        "mailboxState": mailbox,
        "returnsToArchive": false,
        "starred": false,
        "read": true,
    });
    if let (Some(base), Some(extra)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in extra {
            base.insert(k.clone(), v.clone());
        }
    }
    json("200 OK", &base.to_string())
}

fn spawn_ensure(rig: &Rig, query: &ViewQuery) -> tokio::task::JoinHandle<()> {
    let core = rig.core.clone();
    let query = query.clone();
    tokio::spawn(async move { ensure_loaded(&core, ACCOUNT, &query).await })
}

#[tokio::test]
async fn a_stream_never_fetched_is_not_loaded_rather_than_empty() {
    let rig = Rig::new().await;
    let snap = rig.snap(&sent());
    assert!(!snap.loaded);
    assert!(snap.rows.is_empty());
}

#[tokio::test]
async fn a_stream_opened_before_the_session_token_arrives_still_loads() {
    let rig = Rig::new().await;
    rig.core.auth().forget(ACCOUNT);
    rig.script
        .on("POST", "/v1/auth/refresh", refreshed("fresh"))
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert_eq!(rig.hits("/v1/auth/refresh"), 1);
    assert_eq!(rig.ids(&sent()), ["a"]);
    assert!(rig.snap(&sent()).loaded);
}

#[tokio::test]
async fn a_lost_session_does_not_start_a_load() {
    let rig = Rig::new().await;
    rig.core.auth().forget(ACCOUNT);
    rig.script.on(
        "POST",
        "/v1/auth/refresh",
        error("401 Unauthorized", "invalid_credentials"),
    );
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert_eq!(rig.hits("/v1/messages"), 0);
    assert!(!rig.snap(&sent()).loading);
}

#[tokio::test]
async fn rows_that_could_not_open_while_locked_are_fetched_again_once_the_vault_opens() {
    let rig = Rig::new().await;
    let sealed = item(
        "a",
        "2026-08-20T12:00:00Z",
        j!({"encryptedPreview": "AAAA"}),
    );
    rig.script
        .on(
            "GET",
            "/v1/messages?",
            page(std::slice::from_ref(&sealed), None),
        )
        .on("GET", "/v1/messages?", page(&[sealed], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert!(rig.snap(&sent()).rows[0].is_locked());
    reopen_locked(rig.core.clone(), ACCOUNT.to_owned()).await;
    assert_eq!(rig.hits("/v1/messages?"), 2);
}

#[tokio::test]
async fn an_opened_vault_does_not_refetch_streams_that_decrypted() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    reopen_locked(rig.core.clone(), ACCOUNT.to_owned()).await;
    assert_eq!(rig.hits("/v1/messages?"), 1);
}

#[tokio::test]
async fn rows_that_could_not_open_are_fetched_again_after_the_account_keys_change() {
    let rig = Rig::new().await;
    let sealed = item(
        "a",
        "2026-08-20T12:00:00Z",
        j!({"encryptedPreview": "AAAA"}),
    );
    rig.script
        .on(
            "GET",
            "/v1/messages?",
            page(std::slice::from_ref(&sealed), None),
        )
        .on("GET", "/v1/messages?", page(&[sealed], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert!(rig.snap(&sent()).rows[0].waits_for_key());
    reopen_sealed(rig.core.clone(), ACCOUNT.to_owned()).await;
    assert_eq!(rig.hits("/v1/messages?"), 2);
}

#[tokio::test]
async fn rows_without_a_preview_are_not_refetched_after_the_account_keys_change() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    reopen_sealed(rig.core.clone(), ACCOUNT.to_owned()).await;
    assert_eq!(rig.hits("/v1/messages?"), 1);
}

#[tokio::test]
async fn a_conversation_is_found_by_its_thread_key_whichever_row_stands_for_it() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a"), row("b")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let mailbox = rig.core.mailbox();
    assert_eq!(
        mailbox.find_thread(ACCOUNT, "b").map(|r| r.id),
        Some("b".into())
    );
    assert_eq!(mailbox.find_thread(ACCOUNT, "gone"), None);
}

#[tokio::test]
async fn a_moved_row_stays_findable_for_undo_after_its_own_realtime_echo() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    patch(
        &rig.core,
        ACCOUNT,
        "a",
        &Patch {
            folder: Some(MailFolder::System(SystemFolder::Archive)),
            ..Patch::default()
        },
    );
    assert!(rig.ids(&sent()).is_empty());
    let mut echoed = rig.core.mailbox().find_any(ACCOUNT, "a").expect("detached");
    echoed.folder = MailFolder::System(SystemFolder::Archive);
    let epoch = rig.core.mailbox().with_book(ACCOUNT, |b| b.epoch);
    realtime::place(&rig.core, ACCOUNT, epoch, echoed);
    let found = rig
        .core
        .mailbox()
        .find_any(ACCOUNT, "a")
        .expect("still known");
    assert!(found.folder.is(SystemFolder::Archive));
}

#[tokio::test]
async fn it_is_loading_then_loaded_and_empty_and_does_not_refetch_an_empty_folder() {
    let rig = Rig::new().await;
    let gate = rig.script.gate("GET", "/v1/messages?");
    let task = spawn_ensure(&rig, &sent());
    rig.until("the request", |r| r.hits("/v1/messages?") == 1)
        .await;
    let snap = rig.snap(&sent());
    assert!(snap.loading);
    assert!(!snap.loaded);
    gate.send(page(&[], None)).expect("gate");
    task.await.expect("task");
    let snap = rig.snap(&sent());
    assert!(snap.loaded && !snap.loading && snap.rows.is_empty());
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert_eq!(rig.hits("/v1/messages?"), 1);
}

#[tokio::test]
async fn a_failed_first_load_stays_an_error_and_only_retry_refetches() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/messages?",
            error("503 Service Unavailable", "offline"),
        )
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let snap = rig.snap(&sent());
    assert!(!snap.loaded);
    assert!(snap.load_error.is_some());
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    assert_eq!(rig.hits("/v1/messages?"), 1);
    retry(&rig.core, ACCOUNT, &sent()).await;
    let snap = rig.snap(&sent());
    assert!(snap.loaded && snap.load_error.is_none());
    assert_eq!(rig.ids(&sent()), ["a"]);
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_rows_and_marks_the_error() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    let gate = rig.script.gate("GET", "/v1/messages?");
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let core = rig.core.clone();
    let task = tokio::spawn(async move { refresh(&core, ACCOUNT, &[sent()]).await });
    rig.until("the refresh", |r| r.hits("/v1/messages?") == 2)
        .await;
    let snap = rig.snap(&sent());
    assert!(snap.refreshing && !snap.loading);
    gate.send(error("500 Internal Server Error", "down"))
        .expect("gate");
    task.await.expect("task");
    let snap = rig.snap(&sent());
    assert_eq!(rig.ids(&sent()), ["a"]);
    assert!(snap.loaded && !snap.refreshing);
    assert!(snap.load_error.is_some());
}

#[tokio::test]
async fn a_failed_next_page_is_reported_apart_from_the_list() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], Some("c2")))
        .on(
            "GET",
            "/v1/messages?",
            error("500 Internal Server Error", "page"),
        );
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    load_more(&rig.core, ACCOUNT, &sent()).await;
    let snap = rig.snap(&sent());
    assert!(snap.load_error.is_none());
    assert!(snap.more_error.is_some());
    assert!(!snap.loading_more);
    assert!(rig.stub.requests()[1].path.contains("cursor=c2"));
}

#[tokio::test]
async fn an_older_first_page_that_lands_after_a_newer_one_is_dropped() {
    let rig = Rig::new().await;
    let old = rig.script.gate("GET", "/v1/messages?");
    rig.script
        .on("GET", "/v1/messages?", page(&[row("new")], None));
    let task = spawn_ensure(&rig, &sent());
    rig.until("the first load", |r| r.hits("/v1/messages?") == 1)
        .await;
    refresh(&rig.core, ACCOUNT, &[sent()]).await;
    old.send(page(&[row("old")], None)).expect("gate");
    task.await.expect("task");
    assert_eq!(rig.ids(&sent()), ["new"]);
}

#[tokio::test]
async fn an_optimistic_change_made_during_a_refresh_is_kept() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], None));
    let gate = rig.script.gate("GET", "/v1/messages?");
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let core = rig.core.clone();
    let task = tokio::spawn(async move { refresh(&core, ACCOUNT, &[sent()]).await });
    rig.until("the refresh", |r| r.hits("/v1/messages?") == 2)
        .await;
    patch(
        &rig.core,
        ACCOUNT,
        "a",
        &Patch {
            starred: Some(true),
            ..Patch::default()
        },
    );
    gate.send(page(&[row("a")], None)).expect("gate");
    task.await.expect("task");
    assert!(rig.core.mailbox().find(ACCOUNT, "a").expect("a").starred);
}

#[tokio::test]
async fn a_row_moved_away_during_a_refresh_does_not_come_back() {
    let rig = Rig::new().await;
    let b = item("b", "2026-08-19T12:00:00Z", j!({}));
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a"), b.clone()], None));
    let gate = rig.script.gate("GET", "/v1/messages?");
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let core = rig.core.clone();
    let task = tokio::spawn(async move { refresh(&core, ACCOUNT, &[sent()]).await });
    rig.until("the refresh", |r| r.hits("/v1/messages?") == 2)
        .await;
    patch(
        &rig.core,
        ACCOUNT,
        "a",
        &Patch {
            folder: Some(MailFolder::System(SystemFolder::Trash)),
            ..Patch::default()
        },
    );
    gate.send(page(&[row("a"), b], None)).expect("gate");
    task.await.expect("task");
    assert_eq!(rig.ids(&sent()), ["b"]);
}

#[tokio::test]
async fn a_page_that_lands_after_the_account_is_forgotten_is_dropped() {
    let rig = Rig::new().await;
    let gate = rig.script.gate("GET", "/v1/messages?");
    let task = spawn_ensure(&rig, &sent());
    rig.until("the request", |r| r.hits("/v1/messages?") == 1)
        .await;
    rig.core.mailbox().forget(ACCOUNT);
    gate.send(page(&[row("a")], None)).expect("gate");
    task.await.expect("task");
    assert!(!rig.snap(&sent()).loaded);
}

#[tokio::test]
async fn a_reloaded_first_page_clears_a_stale_next_page_spinner() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], Some("c2")));
    let more = rig.script.gate("GET", "/v1/messages?");
    rig.script
        .on("GET", "/v1/messages?", page(&[row("a")], Some("c2")));
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let core = rig.core.clone();
    let task = tokio::spawn(async move { load_more(&core, ACCOUNT, &sent()).await });
    rig.until("the next page", |r| r.hits("/v1/messages?") == 2)
        .await;
    refresh(&rig.core, ACCOUNT, &[sent()]).await;
    more.send(page(&[item("z", "2026-08-01T12:00:00Z", j!({}))], None))
        .expect("gate");
    task.await.expect("task");
    let snap = rig.snap(&sent());
    assert!(!snap.loading_more);
    assert_eq!(rig.ids(&sent()), ["a"]);
}

#[tokio::test]
async fn a_lookup_tells_a_missing_message_from_a_failed_fetch() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/messages/gone",
            error("404 Not Found", "not_found"),
        )
        .on(
            "GET",
            "/v1/messages/flaky",
            error("502 Bad Gateway", "network"),
        );
    assert_eq!(resolve(&rig.core, ACCOUNT, "gone").await, Lookup::Missing);
    assert!(matches!(
        resolve(&rig.core, ACCOUNT, "flaky").await,
        Lookup::Error(Some(_))
    ));
}

#[tokio::test]
async fn a_found_lookup_is_pinned_and_served_from_cache() {
    let rig = Rig::new().await;
    rig.script.on(
        "GET",
        "/v1/messages/m1",
        json(
            "200 OK",
            &item("m1", "2026-08-20T12:00:00Z", j!({"attachments": []})).to_string(),
        ),
    );
    let Lookup::Found(found) = resolve(&rig.core, ACCOUNT, "m1").await else {
        panic!("found");
    };
    assert_eq!(found.id, "m1");
    assert_eq!(
        rig.core.mailbox().pinned(ACCOUNT).map(|p| p.id),
        Some("m1".into())
    );
    assert!(matches!(
        resolve(&rig.core, ACCOUNT, "m1").await,
        Lookup::Found(_)
    ));
    assert_eq!(rig.hits("/v1/messages/m1"), 1);
}

#[tokio::test]
async fn counts_asked_for_during_a_fetch_are_fetched_again_so_the_last_answer_wins() {
    let rig = Rig::new().await;
    let first = rig.script.gate("GET", "/v1/messages/counts");
    rig.script.on(
        "GET",
        "/v1/messages/counts",
        json(
            "200 OK",
            r#"{"inbox":5,"starred":0,"spam":0,"snoozed":0,"drafts":0}"#,
        ),
    );
    let core = rig.core.clone();
    let task = tokio::spawn(async move { crate::counts::load(&core, ACCOUNT).await });
    rig.until("the counts", |r| r.hits("/v1/messages/counts") == 1)
        .await;
    crate::counts::load(&rig.core, ACCOUNT).await;
    crate::counts::load(&rig.core, ACCOUNT).await;
    first
        .send(json(
            "200 OK",
            r#"{"inbox":9,"starred":0,"spam":0,"snoozed":0,"drafts":0}"#,
        ))
        .expect("gate");
    task.await.expect("task");
    assert_eq!(rig.hits("/v1/messages/counts"), 2);
    assert_eq!(rig.core.counts().data(ACCOUNT).expect("counts").inbox, 5);
}

#[tokio::test]
async fn an_optimistic_read_moves_the_inbox_badge() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/messages/counts",
            json(
                "200 OK",
                r#"{"inbox":3,"starred":0,"spam":0,"snoozed":0,"drafts":0}"#,
            ),
        )
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "r1",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "read": false}),
                    ),
                    1,
                    1,
                )],
                None,
            ),
        );
    crate::counts::load(&rig.core, ACCOUNT).await;
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    patch(
        &rig.core,
        ACCOUNT,
        "r1",
        &Patch {
            unread: Some(false),
            ..Patch::default()
        },
    );
    assert_eq!(rig.core.counts().data(ACCOUNT).expect("counts").inbox, 2);
}

#[tokio::test]
async fn the_mirror_is_shown_before_the_server_answers() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("m1", "inbox", "2026-08-20T12:00:00Z");
    let gate = rig.script.gate("GET", "/v1/threads?");
    let task = spawn_ensure(&rig, &inbox());
    rig.until("the seed", |r| r.snap(&inbox()).loaded).await;
    let snap = rig.snap(&inbox());
    assert!(snap.refreshing);
    assert_eq!(rig.ids(&inbox()), ["m1"]);
    gate.send(threads(
        &[(
            item("s1", "2026-08-21T12:00:00Z", j!({"direction": "received"})),
            1,
            0,
        )],
        None,
    ))
    .expect("gate");
    task.await.expect("task");
    let snap = rig.snap(&inbox());
    assert!(!snap.refreshing && !snap.offline);
    assert_eq!(
        rig.ids(&inbox()),
        ["s1"],
        "mirror rows past the first page are dropped"
    );
}

#[tokio::test]
async fn a_change_made_to_a_mirror_row_survives_the_server_page() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("m1", "inbox", "2026-08-20T12:00:00Z");
    let gate = rig.script.gate("GET", "/v1/threads?");
    let task = spawn_ensure(&rig, &inbox());
    rig.until("the seed", |r| r.snap(&inbox()).loaded).await;
    patch(
        &rig.core,
        ACCOUNT,
        "m1",
        &Patch {
            starred: Some(true),
            ..Patch::default()
        },
    );
    gate.send(threads(
        &[(
            item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
            1,
            0,
        )],
        None,
    ))
    .expect("gate");
    task.await.expect("task");
    assert!(rig.core.mailbox().find(ACCOUNT, "m1").expect("row").starred);
}

#[tokio::test]
async fn an_empty_mirror_is_not_shown_as_an_empty_folder() {
    let rig = Rig::new().await.with_mirror();
    let gate = rig.script.gate("GET", "/v1/threads?");
    let task = spawn_ensure(&rig, &inbox());
    rig.until("the request", |r| r.hits("/v1/threads?") == 1)
        .await;
    let snap = rig.snap(&inbox());
    assert!(snap.loading && !snap.loaded);
    gate.send(threads(&[], None)).expect("gate");
    task.await.expect("task");
    assert!(rig.snap(&inbox()).loaded);
}

#[tokio::test]
async fn a_failed_load_keeps_the_mirror_rows_offline_until_a_later_success() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("m1", "inbox", "2026-08-20T12:00:00Z");
    rig.script
        .on("GET", "/v1/threads?", error("502 Bad Gateway", "network"))
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let snap = rig.snap(&inbox());
    assert!(snap.loaded && snap.offline && snap.exhausted);
    assert!(snap.load_error.is_none());
    assert_eq!(rig.ids(&inbox()), ["m1"]);
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    assert_eq!(rig.hits("/v1/threads?"), 1);
    retry(&rig.core, ACCOUNT, &inbox()).await;
    let snap = rig.snap(&inbox());
    assert!(snap.loaded && !snap.offline);
}

#[tokio::test]
async fn a_mirror_thread_is_one_row_with_its_aggregates() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("a1", "inbox", "2026-08-01T12:00:00Z");
    rig.mirror_row("a2", "inbox", "2026-08-02T12:00:00Z");
    rig.mirror_sql("UPDATE messages SET thread_root_id = 'a1', read = 0 WHERE id = 'a2'");
    let gate = rig.script.gate("GET", "/v1/threads?");
    let task = spawn_ensure(&rig, &inbox());
    rig.until("the seed", |r| r.snap(&inbox()).loaded).await;
    let rows = rig.snap(&inbox()).rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "a2");
    assert_eq!(rows[0].thread_root_id.as_deref(), Some("a1"));
    assert_eq!(rows[0].thread_count, Some(2));
    assert!(rows[0].unread);
    drop(gate);
    task.await.expect("task");
}

#[tokio::test]
async fn a_failed_action_rolls_back_every_field_it_touched() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "t1",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "mailboxState": "trash", "returnsToArchive": true, "read": true}),
                    ),
                    1,
                    0,
                )],
                None,
            ),
        )
        .on("POST", "/v1/messages/t1/restore", error("500 Internal Server Error", "x"))
        .on("DELETE", "/v1/messages/t1/read", error("500 Internal Server Error", "x"));
    ensure_loaded(&rig.core, ACCOUNT, &trash()).await;
    let err = act(&rig.core, ACCOUNT, "t1", Verb::Restore).await;
    assert!(matches!(err, Err(ActionError::Failed(_))));
    let row = rig
        .core
        .mailbox()
        .find(ACCOUNT, "t1")
        .expect("back in trash");
    assert!(row.folder.is(SystemFolder::Trash));
    assert!(row.returns_to_archive);
    assert!(act(&rig.core, ACCOUNT, "t1", Verb::Unread).await.is_err());
    assert!(!rig.core.mailbox().find(ACCOUNT, "t1").expect("row").unread);
}

#[tokio::test]
async fn restore_goes_to_archive_when_the_home_folder_is_gone() {
    let rig = Rig::new().await;
    let gate = rig.script.gate("POST", "/v1/messages/t1/restore");
    rig.script
        .on(
            "GET",
            "/v1/mail/collections",
            json("200 OK", r#"{"collections":[]}"#),
        )
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "t1",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "mailboxState": "trash", "returnsToArchive": true}),
                    ),
                    1,
                    0,
                )],
                None,
            ),
        );
    crate::collections::load(&rig.core, ACCOUNT).await;
    ensure_loaded(&rig.core, ACCOUNT, &trash()).await;
    let core = rig.core.clone();
    let task = tokio::spawn(async move { act(&core, ACCOUNT, "t1", Verb::Restore).await });
    rig.until("the restore", |r| r.hits("/v1/messages/t1/restore") == 1)
        .await;
    let row = rig.core.mailbox().find_any(ACCOUNT, "t1").expect("row");
    assert!(row.folder.is(SystemFolder::Archive));
    assert!(!row.returns_to_archive);
    gate.send(state("t1", "archive", j!({}))).expect("gate");
    task.await.expect("task").expect("restored");
}

#[tokio::test]
async fn a_confirmed_action_writes_the_server_state_to_the_mirror() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("m1", "inbox", "2026-08-20T12:00:00Z");
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        )
        .on(
            "POST",
            "/v1/messages/m1/star",
            state("m1", "inbox", j!({"starred": true})),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    act(&rig.core, ACCOUNT, "m1", Verb::Star)
        .await
        .expect("starred");
    assert!(rig.core.mailbox().find(ACCOUNT, "m1").expect("row").starred);
    rig.until("the mirror write", |r| {
        r.core
            .mirror()
            .with_conn(ACCOUNT, |conn| {
                conn.query_row("SELECT starred FROM messages WHERE id = 'm1'", [], |row| {
                    row.get::<_, i64>(0)
                })
                .map_err(|e| e.to_string())
            })
            .unwrap_or(0)
            == 1
    })
    .await;
}

#[tokio::test]
async fn a_thread_action_reaches_only_the_eligible_members() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "m2",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "threadRootId": "m1", "threadCount": 2}),
                    ),
                    2,
                    0,
                )],
                None,
            ),
        )
        .on(
            "GET",
            "/v1/messages/m2/thread",
            json(
                "200 OK",
                &j!({"threadRootId": "m1", "items": [
                    item("m1", "2026-08-19T12:00:00Z", j!({"mailboxState": "archive"})),
                    item("m2", "2026-08-20T12:00:00Z", j!({"direction": "received"}))
                ]})
                .to_string(),
            ),
        )
        .on(
            "POST",
            "/v1/messages/m2/archive",
            state("m2", "archive", j!({})),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    act(&rig.core, ACCOUNT, "m2", Verb::Archive)
        .await
        .expect("archived");
    assert_eq!(rig.hits("/v1/messages/m1/archive"), 0);
    assert_eq!(rig.hits("/v1/messages/m2/archive"), 1);
    assert!(rig.ids(&inbox()).is_empty());
}

#[tokio::test]
async fn undoing_a_trash_restores_the_message() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        )
        .on(
            "POST",
            "/v1/messages/m1/trash",
            state("m1", "trash", j!({})),
        )
        .on(
            "POST",
            "/v1/messages/m1/restore",
            state("m1", "inbox", j!({})),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let undo_token = act(&rig.core, ACCOUNT, "m1", Verb::Trash)
        .await
        .expect("trashed")
        .expect("undo");
    assert!(rig.ids(&inbox()).is_empty());
    undo(&rig.core, ACCOUNT, undo_token).await.expect("undone");
    assert_eq!(rig.ids(&inbox()), ["m1"]);
}

#[tokio::test]
async fn a_bulk_move_rolls_back_when_the_batch_fails() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        )
        .on(
            "POST",
            "/v1/mail/batch/move",
            error("500 Internal Server Error", "x"),
        )
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let outcome = move_many(
        &rig.core,
        ACCOUNT,
        &["m1".into()],
        MoveTarget::Archive,
        true,
    )
    .await;
    assert_eq!(outcome, MoveOutcome { ok: 0, failed: 1 });
    assert_eq!(rig.ids(&inbox()), ["m1"]);
}

fn inbox_rows(ids: &[&str]) -> String {
    let rows: Vec<(Value, u64, u64)> = ids
        .iter()
        .map(|id| {
            (
                item(id, "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                1,
                0,
            )
        })
        .collect();
    threads(&rows, None)
}

fn batch(results: &[(&str, &str)]) -> String {
    let results: Vec<Value> = results
        .iter()
        .map(|(id, mailbox)| {
            j!({"messageId": id, "outcome": "ok", "state": {
                "id": id, "mailboxState": mailbox, "returnsToArchive": false,
                "starred": false, "read": true
            }})
        })
        .collect();
    json("200 OK", &j!({ "results": results }).to_string())
}

fn bodies(rig: &Rig, prefix: &str) -> Vec<Value> {
    rig.stub
        .requests()
        .iter()
        .filter(|s| s.path.starts_with(prefix))
        .map(|s| serde_json::from_str(&s.body).expect("json body"))
        .collect()
}

#[tokio::test]
async fn a_bulk_archive_reaches_the_inbox_members_of_a_thread() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "m2",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "threadRootId": "m1", "threadCount": 2}),
                    ),
                    2,
                    0,
                )],
                None,
            ),
        )
        .on(
            "GET",
            "/v1/messages/m2/thread",
            json(
                "200 OK",
                &j!({"threadRootId": "m1", "items": [
                    item("m1", "2026-08-19T12:00:00Z", j!({"direction": "received"})),
                    item("m2", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    item("m0", "2026-08-18T12:00:00Z", j!({"mailboxState": "trash"}))
                ]})
                .to_string(),
            ),
        )
        .on(
            "POST",
            "/v1/mail/batch/move",
            batch(&[("m1", "archive"), ("m2", "archive")]),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let outcome = move_many(
        &rig.core,
        ACCOUNT,
        &["m2".into()],
        MoveTarget::Archive,
        true,
    )
    .await;
    assert_eq!(outcome, MoveOutcome { ok: 1, failed: 0 });
    let sent = bodies(&rig, "/v1/mail/batch/move");
    assert_eq!(sent[0]["messageIds"], j!(["m1", "m2"]));
    assert_eq!(sent[0]["destination"], "archive");
}

#[tokio::test]
async fn undoing_a_bulk_move_sends_each_row_back_where_it_was() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/threads?", inbox_rows(&["m1", "m2"]))
        .on(
            "POST",
            "/v1/mail/batch/move",
            batch(&[("m1", "archive"), ("m2", "archive")]),
        )
        .on(
            "POST",
            "/v1/mail/batch/move",
            batch(&[("m1", "inbox"), ("m2", "inbox")]),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let ids: Vec<String> = vec!["m1".into(), "m2".into()];
    let back = returns(&rig.core, ACCOUNT, &ids);
    let outcome = move_many(&rig.core, ACCOUNT, &ids, MoveTarget::Archive, true).await;
    assert_eq!(outcome, MoveOutcome { ok: 2, failed: 0 });
    assert!(rig.ids(&inbox()).is_empty());
    undo_many(&rig.core, ACCOUNT, back).await.expect("undone");
    let sent = bodies(&rig, "/v1/mail/batch/move");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["destination"], "inbox");
    assert_eq!(sent[1]["messageIds"], j!(["m1", "m2"]));
    let mut back_in = rig.ids(&inbox());
    back_in.sort();
    assert_eq!(back_in, ["m1", "m2"]);
}

#[tokio::test]
async fn a_bulk_trash_counts_failures_and_undo_restores_the_rest() {
    let rig = Rig::new().await;
    rig.script
        .on("GET", "/v1/threads?", inbox_rows(&["m1", "m2"]))
        .on(
            "POST",
            "/v1/messages/m1/trash",
            state("m1", "trash", j!({})),
        )
        .on(
            "POST",
            "/v1/messages/m2/trash",
            error("500 Internal Server Error", "x"),
        )
        .on(
            "POST",
            "/v1/messages/m1/restore",
            state("m1", "inbox", j!({})),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let outcome = act_many(&rig.core, ACCOUNT, &["m1".into(), "m2".into()], Verb::Trash).await;
    assert_eq!((outcome.ok, outcome.failed), (1, 1));
    assert_eq!(rig.ids(&inbox()), ["m2"]);
    undo_many(&rig.core, ACCOUNT, outcome.undo)
        .await
        .expect("undone");
    assert_eq!(rig.hits("/v1/messages/m1/restore"), 1);
    assert_eq!(rig.hits("/v1/messages/m2/restore"), 0);
    let mut back_in = rig.ids(&inbox());
    back_in.sort();
    assert_eq!(back_in, ["m1", "m2"]);
}

#[tokio::test]
async fn labels_apply_at_once_and_take_the_server_answer() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item("m1", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                    1,
                    0,
                )],
                None,
            ),
        )
        .on(
            "POST",
            "/v1/mail/batch/labels",
            json(
                "200 OK",
                r#"{"results":[{"messageId":"m1","outcome":"ok","labelIds":["l1","l9"]}]}"#,
            ),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let outcome = label(
        &rig.core,
        ACCOUNT,
        &["m1".into()],
        &["l1".into()],
        &[],
        true,
    )
    .await
    .expect("labelled");
    assert_eq!(outcome, LabelOutcome::Ok);
    assert_eq!(
        rig.core.mailbox().find(ACCOUNT, "m1").expect("row").labels,
        ["l1", "l9"]
    );
    assert_eq!(
        rig.stub.requests().last().expect("request").body,
        r#"{"messageIds":["m1"],"add":["l1"]}"#
    );
}

#[tokio::test]
async fn delete_forever_removes_the_row_and_reloads() {
    let rig = Rig::new().await;
    let listed = threads(
        &[(
            item(
                "m1",
                "2026-08-20T12:00:00Z",
                j!({"direction": "received", "mailboxState": "trash"}),
            ),
            1,
            0,
        )],
        None,
    );
    rig.script
        .on("GET", "/v1/threads?", listed)
        .on("DELETE", "/v1/messages/m1", no_content())
        .on("GET", "/v1/threads?", threads(&[], None));
    ensure_loaded(&rig.core, ACCOUNT, &trash()).await;
    let outcome = delete_forever(&rig.core, ACCOUNT, &["m1".into()]).await;
    assert_eq!(outcome, MoveOutcome { ok: 1, failed: 0 });
    assert!(rig.ids(&trash()).is_empty());
}

#[tokio::test]
async fn a_next_page_appends_and_keeps_the_listed_thread_row() {
    let rig = Rig::new().await;
    rig.script
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[(
                    item(
                        "a2",
                        "2026-08-20T12:00:00Z",
                        j!({"direction": "received", "threadRootId": "a1"}),
                    ),
                    2,
                    0,
                )],
                Some("c2"),
            ),
        )
        .on(
            "GET",
            "/v1/threads?",
            threads(
                &[
                    (
                        item(
                            "a1",
                            "2026-08-10T12:00:00Z",
                            j!({"direction": "received", "threadRootId": "a1"}),
                        ),
                        2,
                        0,
                    ),
                    (
                        item("b1", "2026-08-09T12:00:00Z", j!({"direction": "received"})),
                        1,
                        0,
                    ),
                ],
                None,
            ),
        );
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    load_more(&rig.core, ACCOUNT, &inbox()).await;
    assert_eq!(rig.ids(&inbox()), ["a2", "b1"]);
    assert!(rig.snap(&inbox()).exhausted);
}

#[tokio::test]
async fn a_deleted_folder_reads_as_missing() {
    let rig = Rig::new().await;
    let folder = ViewQuery::of(MailFolder::Folder(
        "11111111-2222-4333-8444-555555555555".into(),
    ));
    rig.script
        .on("GET", "/v1/threads?", error("404 Not Found", "not_found"));
    ensure_loaded(&rig.core, ACCOUNT, &folder).await;
    let snap = rig.snap(&folder);
    assert!(snap.loaded && snap.missing && snap.rows.is_empty());
}

mod placement {
    use super::*;

    fn mail(id: &str, epoch: i64, folder: MailFolder, direction: Direction) -> MailRow {
        let item: crate::api::messages::MessageListItem = serde_json::from_value(item(
            id,
            "2026-08-20T12:00:00Z",
            j!({"direction": if direction == Direction::Sent { "sent" } else { "received" }}),
        ))
        .expect("item");
        let mut row = MailRow::fallback(&item, "x");
        row.epoch = epoch;
        row.folder = folder;
        row
    }

    fn book(query: &ViewQuery, rows: Vec<MailRow>, auto: bool) -> Book {
        let mut stream = Stream::new(query.clone());
        stream.rows = Arc::new(rows);
        stream.loaded = true;
        let mut book = Book::default();
        book.streams.insert(query.key(), stream);
        if auto {
            book.auto_flush.insert(query.key());
        }
        book
    }

    fn ids(book: &Book, query: &ViewQuery) -> Vec<String> {
        book.streams[&query.key()]
            .rows
            .iter()
            .map(|r| r.id.clone())
            .collect()
    }

    fn selfish(id: &str) -> Vec<String> {
        vec![id.to_owned()]
    }

    #[test]
    fn a_new_row_waits_in_the_buffer_until_flushed() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![mail("a", 10, MailFolder::INBOX, Direction::Received)],
            false,
        );
        realtime::place_in(
            &mut b,
            mail("n", 20, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a"]);
        assert_eq!(b.pending_new[&q.key()].len(), 1);
    }

    #[test]
    fn a_new_row_is_prepended_when_the_list_flushes_itself() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![mail("a", 10, MailFolder::INBOX, Direction::Received)],
            true,
        );
        realtime::place_in(
            &mut b,
            mail("n", 20, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["n", "a"]);
    }

    #[test]
    fn an_older_row_moved_into_the_list_takes_its_place_by_date() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![
                mail("a", 30, MailFolder::INBOX, Direction::Received),
                mail("c", 10, MailFolder::INBOX, Direction::Received),
            ],
            true,
        );
        realtime::place_in(
            &mut b,
            mail("b", 20, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a", "b", "c"]);
        assert!(b.pending_new.get(&q.key()).is_none_or(Vec::is_empty));
    }

    #[test]
    fn an_older_row_past_the_loaded_page_waits_for_the_next_page() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![mail("a", 30, MailFolder::INBOX, Direction::Received)],
            false,
        );
        realtime::place_in(
            &mut b,
            mail("old", 5, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a"]);
        assert!(b.pending_new.get(&q.key()).is_none_or(Vec::is_empty));
        b.streams.get_mut(&q.key()).expect("stream").exhausted = true;
        realtime::place_in(
            &mut b,
            mail("old", 5, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a", "old"]);
    }

    #[test]
    fn a_sent_reply_does_not_open_a_new_inbox_row() {
        let q = inbox();
        let mut b = book(&q, vec![], true);
        realtime::place_in(
            &mut b,
            mail(
                "s",
                20,
                MailFolder::System(SystemFolder::Sent),
                Direction::Sent,
            ),
            &selfish,
        );
        assert!(ids(&b, &q).is_empty());
    }

    #[test]
    fn a_row_that_left_the_view_is_removed() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![mail("a", 10, MailFolder::INBOX, Direction::Received)],
            true,
        );
        realtime::place_in(
            &mut b,
            mail(
                "a",
                10,
                MailFolder::System(SystemFolder::Archive),
                Direction::Received,
            ),
            &selfish,
        );
        assert!(ids(&b, &q).is_empty());
    }

    #[test]
    fn an_older_thread_member_never_replaces_the_listed_row() {
        let q = inbox();
        let mut newer = mail("a2", 20, MailFolder::INBOX, Direction::Received);
        newer.thread_root_id = Some("a1".into());
        let mut older = mail("a1", 10, MailFolder::INBOX, Direction::Received);
        older.thread_root_id = Some("a1".into());
        let mut b = book(&q, vec![newer], true);
        realtime::place_in(&mut b, older, &selfish);
        assert_eq!(ids(&b, &q), ["a2"]);
    }

    #[test]
    fn oldest_sort_appends_only_once_everything_is_loaded() {
        let mut q = inbox();
        q.sort = Sort::Oldest;
        let mut b = book(
            &q,
            vec![mail("a", 10, MailFolder::INBOX, Direction::Received)],
            true,
        );
        realtime::place_in(
            &mut b,
            mail("n", 20, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a"]);
        b.streams.get_mut(&q.key()).expect("stream").exhausted = true;
        realtime::place_in(
            &mut b,
            mail("m", 30, MailFolder::INBOX, Direction::Received),
            &selfish,
        );
        assert_eq!(ids(&b, &q), ["a", "m"]);
    }

    #[test]
    fn a_patched_row_leaves_and_a_rollback_puts_it_back_in_place() {
        let q = inbox();
        let mut b = book(
            &q,
            vec![
                mail("a", 30, MailFolder::INBOX, Direction::Received),
                mail("b", 20, MailFolder::INBOX, Direction::Received),
                mail("c", 10, MailFolder::INBOX, Direction::Received),
            ],
            false,
        );
        let away = Patch {
            folder: Some(MailFolder::System(SystemFolder::Archive)),
            ..Patch::default()
        };
        b.patch("b", &away, &selfish);
        assert_eq!(ids(&b, &q), ["a", "c"]);
        let back = Patch {
            folder: Some(MailFolder::INBOX),
            ..Patch::default()
        };
        b.patch("b", &back, &selfish);
        assert_eq!(ids(&b, &q), ["a", "b", "c"]);
    }
}

#[tokio::test]
async fn a_deleted_hint_removes_the_row_and_a_stale_rev_is_ignored() {
    let rig = Rig::new().await;
    rig.script.on(
        "GET",
        "/v1/messages?",
        page(&[row("a"), item("b", "2026-08-19T12:00:00Z", j!({}))], None),
    );
    ensure_loaded(&rig.core, ACCOUNT, &sent()).await;
    let hint = |kind: &str, id: &str, rev: Option<i64>| crate::realtime::Hint {
        account_id: ACCOUNT.to_owned(),
        kind: crate::realtime::HintKind::parse(kind),
        id: Some(id.to_owned()),
        thread_id: None,
        rev,
    };
    apply_hint(&rig.core, &hint("message.deleted", "a", None));
    assert_eq!(rig.ids(&sent()), ["b"]);
    rig.script.on(
        "GET",
        "/v1/messages/b",
        json(
            "200 OK",
            &item("b", "2026-08-19T12:00:00Z", j!({"starred": true})).to_string(),
        ),
    );
    apply_hint(&rig.core, &hint("message.updated", "b", Some(2)));
    rig.until("the update", |r| {
        r.core
            .mailbox()
            .find(ACCOUNT, "b")
            .is_some_and(|b| b.starred)
    })
    .await;
    apply_hint(&rig.core, &hint("message.updated", "b", Some(1)));
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(rig.hits("/v1/messages/b"), 1);
}

#[test]
fn the_stream_key_matches_the_web() {
    let mut q = ViewQuery::of(MailFolder::Label("l1".into()));
    q.labels = vec!["b".into(), "a".into()];
    q.unread = true;
    q.direct = true;
    assert_eq!(q.key(), "l-l1|newest|1|-|0|D|L:a,b");
}

#[test]
fn view_params_follow_the_endpoint_table() {
    let p = sent().params().expect("sent");
    assert_eq!(
        p.query(),
        "direction=sent&mailbox=inbox&sort=newest&limit=50"
    );
    assert!(!sent().threaded());
    let p = ViewQuery::of(MailFolder::System(SystemFolder::Starred))
        .params()
        .expect("starred");
    assert_eq!(p.query(), "starred=true&sort=newest&limit=50");
    let mut label = ViewQuery::of(MailFolder::Label("l1".into()));
    label.labels = vec!["l2".into()];
    assert_eq!(
        label.params().expect("label").query(),
        "labelIds=l1&sort=newest&limit=50"
    );
    assert!(
        ViewQuery::of(MailFolder::System(SystemFolder::Drafts))
            .params()
            .is_none()
    );
}

#[test]
fn the_inbox_holds_own_replies_and_starred_skips_the_bins() {
    let item: crate::api::messages::MessageListItem =
        serde_json::from_value(row("s")).expect("item");
    let mut reply = MailRow::fallback(&item, "x");
    assert!(reply.folder.is(SystemFolder::Sent));
    assert!(inbox().matches(&reply, &|id| vec![id.to_owned()]));
    reply.starred = true;
    reply.folder = MailFolder::System(SystemFolder::Trash);
    let starred = ViewQuery::of(MailFolder::System(SystemFolder::Starred));
    assert!(!starred.matches(&reply, &|id| vec![id.to_owned()]));
}

#[test]
fn a_folder_view_holds_its_subfolders_unless_direct() {
    let item: crate::api::messages::MessageListItem = serde_json::from_value(item(
        "m",
        "2026-08-20T12:00:00Z",
        j!({"mailboxState": "folder", "folderId": "child"}),
    ))
    .expect("item");
    let row = MailRow::fallback(&item, "x");
    let tree = |id: &str| {
        if id == "parent" {
            vec!["parent".to_owned(), "child".to_owned()]
        } else {
            vec![id.to_owned()]
        }
    };
    let mut q = ViewQuery::of(MailFolder::Folder("parent".into()));
    assert!(q.matches(&row, &tree));
    q.direct = true;
    assert!(!q.matches(&row, &tree));
}

#[test]
fn the_selector_covers_inbox_but_not_the_bins() {
    let selector = inbox().selector().expect("inbox");
    assert_eq!(
        serde_json::to_string(&selector).expect("json"),
        r#"{"unit":"threads","mailbox":"inbox"}"#
    );
    assert!(trash().selector().is_none());
    assert!(sent().selector().is_none());
}

#[test]
fn day_buckets_follow_the_local_calendar() {
    use buckets::{DayBucket, bucket_in};
    let tz = jiff::tz::TimeZone::get("Europe/Berlin").expect("tz");
    let ms = |s: &str| s.parse::<jiff::Timestamp>().expect("ts").as_millisecond();
    let now = ms("2026-08-20T10:00:00Z");
    assert_eq!(
        bucket_in(ms("2026-08-19T22:30:00Z"), now, &tz),
        DayBucket::Today
    );
    assert_eq!(
        bucket_in(ms("2026-08-19T21:30:00Z"), now, &tz),
        DayBucket::ThisWeek
    );
    assert_eq!(
        bucket_in(ms("2026-08-14T10:00:01Z"), now, &tz),
        DayBucket::ThisWeek
    );
    assert_eq!(
        bucket_in(ms("2026-08-14T10:00:00Z"), now, &tz),
        DayBucket::Earlier
    );
    assert_eq!(
        bucket_in(ms("2026-08-21T10:00:00Z"), now, &tz),
        DayBucket::Earlier
    );
}

#[test]
fn back_from_snooze_needs_an_unread_inbox_row_past_its_time() {
    let item: crate::api::messages::MessageListItem = serde_json::from_value(item(
        "m",
        "2026-08-20T12:00:00Z",
        j!({"direction": "received", "read": false, "snoozedUntil": "2026-08-20T09:00:00Z"}),
    ))
    .expect("item");
    let mut row = MailRow::fallback(&item, "x");
    let now = "2026-08-20T10:00:00Z"
        .parse::<jiff::Timestamp>()
        .expect("ts")
        .as_millisecond();
    assert!(row.returned_from_snooze(now));
    assert!(!row.returned_from_snooze(now - 3_600_001));
    row.unread = false;
    assert!(!row.returned_from_snooze(now));
}

#[test]
fn an_open_row_that_left_the_list_stays_in_place() {
    use sticky::{track_open_row, with_open_row};
    let mk = |id: &str| {
        let item: crate::api::messages::MessageListItem =
            serde_json::from_value(row(id)).expect("item");
        MailRow::fallback(&item, "x")
    };
    let rows = vec![mk("a"), mk("b"), mk("c")];
    let sticky = track_open_row(&rows, Some("b"), None).expect("sticky");
    assert_eq!(sticky.index, 1);
    let after = vec![mk("a"), mk("c")];
    let kept = track_open_row(&after, Some("b"), Some(&sticky));
    assert_eq!(kept.as_ref(), Some(&sticky));
    let shown: Vec<String> = with_open_row(&after, kept.as_ref(), Some("b"), |_| None)
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(shown, ["a", "b", "c"]);
    assert!(track_open_row(&after, Some("b"), None).is_none());
    assert_eq!(
        with_open_row(&after, Some(&sticky), Some("c"), |_| None).len(),
        2
    );
}

#[tokio::test]
async fn a_thread_keeps_messages_whose_preview_cannot_be_opened() {
    let rig = Rig::new().await;
    rig.script.on(
        "GET",
        "/v1/messages/m2/thread",
        json(
            "200 OK",
            &j!({
                "threadRootId": "m1",
                "items": [
                    item("m1", "2026-08-20T12:00:00Z", j!({"threadRootId": "m1"})),
                    item("m2", "2026-08-21T12:00:00Z", j!({"threadRootId": "m1", "encryptedPreview": "!!"})),
                ],
            })
            .to_string(),
        ),
    );
    let view = thread::hydrate(&rig.core, ACCOUNT, "m2")
        .await
        .expect("thread")
        .expect("items");
    let sealed: Vec<_> = view
        .entries
        .iter()
        .map(|e| (e.row.id.as_str(), e.row.sealed.clone()))
        .collect();
    assert_eq!(
        sealed,
        [
            (
                "m1",
                row::Sealed::Failed {
                    code: "missing_preview".into()
                }
            ),
            (
                "m2",
                row::Sealed::Failed {
                    code: "invalid_ciphertext".into()
                }
            ),
        ]
    );
    assert_eq!(view.seed, "m2");
}

#[tokio::test]
async fn a_cached_thread_comes_from_the_mirror_without_a_request() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("a1", "inbox", "2026-08-20T12:00:00Z");
    rig.mirror_row("a2", "inbox", "2026-08-21T12:00:00Z");
    rig.mirror_sql("UPDATE messages SET thread_root_id = 'a1'");
    let view = thread::cached(&rig.core, ACCOUNT, "a2")
        .await
        .expect("cached");
    assert!(view.from_mirror);
    assert_eq!(view.seed, "a2");
    assert_eq!(
        view.entries
            .iter()
            .map(|e| e.row.id.as_str())
            .collect::<Vec<_>>(),
        ["a1", "a2"]
    );
    assert!(
        thread::cached(&rig.core, ACCOUNT, "elsewhere")
            .await
            .is_none()
    );
    assert!(rig.stub.requests().is_empty());
}

#[tokio::test]
async fn a_mirrored_body_opens_without_a_request() {
    let rig = Rig::new().await.with_mirror();
    rig.mirror_row("b1", "inbox", "2026-08-20T12:00:00Z");
    rig.mirror_sql(
        "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
         SELECT rowid, CAST('Content-Type: text/plain; charset=utf-8\r\n\r\nSee you at noon.\r\n' AS BLOB), \
         'See you at noon.', 60, '2026-08-31T10:00:00Z' FROM messages WHERE id = 'b1'",
    );
    let loaded = body::load(
        &rig.core,
        ACCOUNT,
        "b1",
        Default::default(),
        Default::default(),
    )
    .await
    .expect("body");
    assert!(loaded.cached);
    assert!(
        loaded
            .rendered
            .content_text
            .as_deref()
            .is_some_and(|t| t.contains("See you at noon."))
    );
    assert!(loaded.text.main.contains("See you at noon."));
    assert!(rig.stub.requests().is_empty());
}

#[tokio::test]
async fn a_body_tells_a_deleted_message_from_a_failed_decrypt() {
    let rig = Rig::new().await;
    rig.script.on(
        "GET",
        "/v1/messages/gone",
        error("404 Not Found", "not_found"),
    );
    for _ in 0..3 {
        rig.script
            .on(
                "GET",
                "/v1/messages/bad",
                json(
                    "200 OK",
                    r#"{"body":{"path":"/blobs/bad"},"attachments":[]}"#,
                ),
            )
            .on("GET", "/blobs/bad", json("200 OK", "garbage"));
    }
    assert_eq!(
        body::load(
            &rig.core,
            ACCOUNT,
            "gone",
            Default::default(),
            Default::default()
        )
        .await,
        Err(body::BodyError::Missing)
    );
    let steps = std::sync::Mutex::new(Vec::new());
    let failed = body::load_watched(
        &rig.core,
        ACCOUNT,
        "bad",
        Default::default(),
        Default::default(),
        |step| steps.lock().unwrap().push(step),
    )
    .await;
    assert_eq!(
        steps.into_inner().unwrap(),
        vec![
            body::Step::Decrypting,
            body::Step::Retrying,
            body::Step::Decrypting,
            body::Step::Retrying,
            body::Step::Decrypting,
        ]
    );
    assert!(
        matches!(failed, Err(body::BodyError::Decrypt(_))),
        "{failed:?}"
    );
    assert_eq!(rig.hits("/blobs/bad"), 3);
}

mod matching {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::mailbox::selection::{self, JobEnd, Step};

    fn progress(units: u64, cursor: Option<&str>, failures: &[(&str, &str)]) -> String {
        let failures: Vec<Value> = failures
            .iter()
            .map(|(id, outcome)| j!({"messageId": id, "outcome": outcome}))
            .collect();
        json(
            "200 OK",
            &j!({"units": units, "messages": units, "failures": failures, "nextCursor": cursor})
                .to_string(),
        )
    }

    fn selector() -> crate::api::messages::MailSelector {
        let mut s = inbox().selector().expect("selector");
        s.as_of = Some("2026-12-01T10:00:00Z".into());
        s
    }

    #[tokio::test]
    async fn a_job_pages_until_the_cursor_runs_out() {
        let rig = Rig::new().await;
        rig.script
            .on(
                "POST",
                "/v1/mail/selection/move",
                progress(100, Some("c1"), &[]),
            )
            .on("POST", "/v1/mail/selection/move", progress(30, None, &[]));
        let seen = Mutex::new(Vec::new());
        let report = selection::run(
            &rig.core,
            ACCOUNT,
            &selector(),
            &[Step::Move(MoveTarget::Archive)],
            130,
            &AtomicBool::new(false),
            |_, done| seen.lock().expect("seen").push(done),
        )
        .await;
        assert_eq!(report.end, JobEnd::Done);
        assert_eq!(report.done, 130);
        assert_eq!(*seen.lock().expect("seen"), [0, 100, 130]);
        let sent = bodies(&rig, "/v1/mail/selection/move");
        assert_eq!(sent[0]["selector"]["asOf"], "2026-12-01T10:00:00Z");
        assert!(sent[0].get("cursor").is_none());
        assert_eq!(sent[1]["cursor"], "c1");
        assert_eq!(sent[1]["destination"], "archive");
    }

    #[tokio::test]
    async fn stop_ends_the_job_after_the_page_in_flight() {
        let rig = Rig::new().await;
        rig.script.on(
            "POST",
            "/v1/mail/selection/move",
            progress(100, Some("c1"), &[]),
        );
        let report = selection::run(
            &rig.core,
            ACCOUNT,
            &selector(),
            &[Step::Move(MoveTarget::Inbox)],
            300,
            &AtomicBool::new(true),
            |_, _| {},
        )
        .await;
        assert_eq!(report.end, JobEnd::Stopped);
        assert_eq!(report.done, 100);
        assert_eq!(rig.hits("/v1/mail/selection/move"), 1);
    }

    #[tokio::test]
    async fn a_failed_page_ends_the_job_and_skips_later_steps() {
        let rig = Rig::new().await;
        rig.script
            .on(
                "POST",
                "/v1/mail/selection/labels",
                progress(100, Some("c1"), &[]),
            )
            .on(
                "POST",
                "/v1/mail/selection/labels",
                error("500 Internal Server Error", "x"),
            );
        let report = selection::run(
            &rig.core,
            ACCOUNT,
            &selector(),
            &[
                Step::Labels {
                    add: vec!["l1".into()],
                    remove: Vec::new(),
                },
                Step::Move(MoveTarget::Archive),
            ],
            200,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await;
        assert_eq!(report.end, JobEnd::Failed);
        assert_eq!((report.step, report.done), (0, 100));
        assert_eq!(rig.hits("/v1/mail/selection/move"), 0);
    }

    #[tokio::test]
    async fn label_limits_are_told_apart_from_retryable_failures() {
        let rig = Rig::new().await;
        rig.script.on(
            "POST",
            "/v1/mail/selection/labels",
            progress(3, None, &[("m1", "too_many_labels"), ("m2", "not_found")]),
        );
        let report = selection::run(
            &rig.core,
            ACCOUNT,
            &selector(),
            &[Step::Labels {
                add: vec!["l1".into()],
                remove: Vec::new(),
            }],
            3,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await;
        assert_eq!(report.end, JobEnd::Done);
        assert_eq!(report.limited, 1);
        assert_eq!(report.retry, ["m2"]);
    }
}

#[tokio::test]
async fn a_reloaded_first_page_drops_buffered_rows_older_than_it() {
    let rig = Rig::new().await;
    let listed = || {
        threads(
            &[(
                item("a", "2026-08-20T12:00:00Z", j!({"direction": "received"})),
                1,
                0,
            )],
            Some("next"),
        )
    };
    rig.script
        .on("GET", "/v1/threads?", listed())
        .on("GET", "/v1/threads?", listed());
    ensure_loaded(&rig.core, ACCOUNT, &inbox()).await;
    let buffered = |id: &str, stored: &str| {
        let item: crate::api::messages::MessageListItem =
            serde_json::from_value(item(id, stored, j!({"direction": "received"}))).expect("item");
        MailRow::fallback(&item, "x")
    };
    let old = buffered("old", "2026-08-01T12:00:00Z");
    let new = buffered("new", "2026-09-01T12:00:00Z");
    rig.core.mailbox().with_book(ACCOUNT, |b| {
        b.pending_new.insert(inbox().key(), vec![new, old]);
    });
    refresh(&rig.core, ACCOUNT, &[inbox()]).await;
    let kept: Vec<String> = rig.core.mailbox().with_book(ACCOUNT, |b| {
        b.pending_new[&inbox().key()]
            .iter()
            .map(|r| r.id.clone())
            .collect()
    });
    assert_eq!(kept, ["new"]);
}

mod search {
    use super::*;

    fn searching(text: &str) -> ViewQuery {
        ViewQuery {
            search: Some(SearchSpec {
                text: text.to_owned(),
                relevance: true,
            }),
            ..inbox()
        }
    }

    fn indexed(rig: &Rig, id: &str, subject: &str, body: &str, stored_at: &str) {
        rig.core
            .mirror()
            .with_conn(ACCOUNT, |conn| {
                thelemail_search::functions::register(conn).map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, \
                     sender_display, sender_address, snippet, read, synced_at, preview_state) \
                     VALUES (?1,'received','inbox',?2,?3,'Ada','ada@calloway.test','',0,'t','ok')",
                    rusqlite::params![id, stored_at, subject],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT INTO bodies (rowid, plain_text, size_bytes, last_access) \
                     VALUES ((SELECT rowid FROM messages WHERE id = ?1), ?2, 10, 't')",
                    rusqlite::params![id, body],
                )
                .map_err(|e| e.to_string())?;
                thelemail_store::index::refresh(conn, id).map_err(|e| e.to_string())?;
                Ok(())
            })
            .expect("indexed");
    }

    #[tokio::test]
    async fn a_search_stream_lists_local_matches_with_their_excerpts() {
        let rig = Rig::new().await.with_mirror();
        indexed(
            &rig,
            "m1",
            "Quarterly budget",
            "call the plumber about the bathroom",
            "2026-08-01T10:00:00Z",
        );
        indexed(
            &rig,
            "m2",
            "Holiday",
            "flights are booked",
            "2026-08-02T10:00:00Z",
        );
        let query = searching("plumber");
        ensure_loaded(&rig.core, ACCOUNT, &query).await;
        assert_eq!(rig.ids(&query), vec!["m1"]);
        let state = rig
            .core
            .mailbox()
            .search_state(ACCOUNT, &query)
            .expect("state");
        assert_eq!(state.matches, 1);
        let hit = state.hits.get("m1").expect("hit");
        assert_eq!(hit.excerpt.as_ref().expect("excerpt").spans.len(), 1);
        assert_eq!(rig.hits("/v1/"), 0, "search never asks the server");
    }

    #[tokio::test]
    async fn starring_a_result_keeps_it_in_the_results() {
        let rig = Rig::new().await.with_mirror();
        indexed(
            &rig,
            "m1",
            "Quarterly budget",
            "numbers",
            "2026-08-01T10:00:00Z",
        );
        let query = searching("budget");
        ensure_loaded(&rig.core, ACCOUNT, &query).await;
        patch(
            &rig.core,
            ACCOUNT,
            "m1",
            &Patch {
                starred: Some(true),
                ..Patch::default()
            },
        );
        let rows = rig.snap(&query).rows;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].starred);
    }

    #[tokio::test]
    async fn an_invalid_query_reports_its_error_instead_of_no_matches() {
        let rig = Rig::new().await.with_mirror();
        let query = searching("in:nowhere-folder");
        ensure_loaded(&rig.core, ACCOUNT, &query).await;
        let state = rig
            .core
            .mailbox()
            .search_state(ACCOUNT, &query)
            .expect("state");
        assert!(state.error.is_some());
        assert!(rig.snap(&query).loaded);
        assert!(rig.ids(&query).is_empty());
    }

    #[tokio::test]
    async fn results_past_the_first_page_load_on_demand() {
        let rig = Rig::new().await.with_mirror();
        for i in 0..60 {
            indexed(
                &rig,
                &format!("m{i:02}"),
                "Invoice",
                "monthly invoice",
                &format!("2026-08-01T10:{i:02}:00Z"),
            );
        }
        let query = ViewQuery {
            search: Some(SearchSpec {
                text: "invoice".into(),
                relevance: false,
            }),
            ..inbox()
        };
        ensure_loaded(&rig.core, ACCOUNT, &query).await;
        let snap = rig.snap(&query);
        assert_eq!(snap.rows.len(), PAGE_SIZE);
        assert!(!snap.exhausted);
        assert_eq!(snap.rows[0].id, "m59");
        load_more(&rig.core, ACCOUNT, &query).await;
        let snap = rig.snap(&query);
        assert_eq!(snap.rows.len(), 60);
        assert!(snap.exhausted);
    }

    #[tokio::test]
    async fn the_preview_returns_top_matches_and_word_completions() {
        let rig = Rig::new().await.with_mirror();
        indexed(
            &rig,
            "m1",
            "Plumbing",
            "the plumber came by",
            "2026-08-01T10:00:00Z",
        );
        let preview = crate::search::preview(&rig.core, ACCOUNT, "plu").expect("preview");
        assert!(preview.rows.is_empty(), "a bare word is not a prefix");
        assert!(preview.completions.terms.contains(&"plumber".to_owned()));
        let preview = crate::search::preview(&rig.core, ACCOUNT, "plumber").expect("preview");
        assert_eq!(preview.rows.len(), 1);
        assert_eq!(preview.matches, 1);
        let broken = crate::search::preview(&rig.core, ACCOUNT, "from:").expect("preview");
        assert!(broken.error.is_some());
    }
}
