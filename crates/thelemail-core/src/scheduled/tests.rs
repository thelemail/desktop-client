use std::time::Duration;

use super::*;
use crate::api::scheduled::{ScheduledKind, ScheduledList, ScheduledStatus};
use crate::stub::{ACCOUNT, Stub, json};

const LIST: &str = r#"{"items":[
 {"id":"b","kind":"external","status":"pending","scheduledAt":"2026-12-02T09:00:00+01:00","createdAt":"2026-11-30T10:00:00Z","sentMessageId":"s1","encryptedPreview":"AAAA","previewKeyFingerprint":"FP"},
 {"id":"a","kind":"internal","status":"failed","scheduledAt":"2026-12-02T07:30:00Z","createdAt":"2026-11-30T10:00:00Z"},
 {"id":"c","kind":"internal","status":"held_for_review","scheduledAt":"soon","createdAt":"2026-11-30T10:00:00Z"}
]}"#;

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

fn open_mirror(core: &Core) {
    let conn = rusqlite::Connection::open_in_memory().expect("db");
    thelemail_store::migrations::migrate(&conn).expect("migrate");
    core.mirror()
        .adopt_connection(ACCOUNT, conn)
        .expect("adopt");
}

#[test]
fn scheduled_sends_parse_every_documented_field() {
    let list: ScheduledList = serde_json::from_str(LIST).expect("list");
    let first = &list.items[0];
    assert_eq!(first.kind, ScheduledKind::External);
    assert_eq!(first.status, ScheduledStatus::Pending);
    assert_eq!(first.sent_message_id.as_deref(), Some("s1"));
    assert_eq!(first.encrypted_preview.as_deref(), Some("AAAA"));
    assert_eq!(list.items[1].status, ScheduledStatus::Failed);
    assert_eq!(
        list.items[2].status,
        ScheduledStatus::Other("held_for_review".into())
    );
}

#[test]
fn scheduled_sends_order_by_instant_with_unreadable_times_last() {
    let list: ScheduledList = serde_json::from_str(LIST).expect("list");
    let ids: Vec<_> = soonest_first(list.items)
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, ["a", "b", "c"]);
}

#[tokio::test]
async fn the_count_comes_from_the_snapshot_until_the_list_loads() {
    let stub = Stub::start(|_, _| json("200 OK", LIST)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    assert_eq!(core.scheduled().count(ACCOUNT), None);
    restore(&core, ACCOUNT, &[CountRow::new(SCOPE, 7, 0)]);
    assert_eq!(core.scheduled().count(ACCOUNT), Some(7));
    load(&core, ACCOUNT).await;
    assert_eq!(core.scheduled().count(ACCOUNT), Some(3));
    let saved = crate::counts::snapshot(&core, ACCOUNT);
    assert_eq!(saved, vec![CountRow::new(SCOPE, 3, 0)]);
}

const CANCELLED: &str = r#"{"scheduledSend":{"id":"b","kind":"external","status":"cancelled","scheduledAt":"2026-12-02T09:00:00+01:00","createdAt":"2026-11-30T10:00:00Z"}}"#;

fn ids(core: &Core) -> Vec<String> {
    core.scheduled()
        .get(ACCOUNT)
        .data()
        .map(|rows| rows.iter().map(|r| r.id.clone()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn cancelling_drops_the_send_and_asks_the_server_once() {
    let stub = Stub::start(|seen, _| match seen.method.as_str() {
        "DELETE" => json("200 OK", CANCELLED),
        _ => json("200 OK", LIST),
    })
    .await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    load(&core, ACCOUNT).await;
    assert_eq!(ids(&core), ["a", "b", "c"]);
    let rows = core.scheduled().get(ACCOUNT).data().cloned().expect("rows");
    assert!(rows.iter().all(|r| r.unreadable));
    cancel(&core, ACCOUNT, "b").await.expect("cancelled");
    let deletes: Vec<String> = stub
        .requests()
        .into_iter()
        .filter(|s| s.method == "DELETE")
        .map(|s| s.path)
        .collect();
    assert_eq!(deletes, ["/v1/scheduled-sends/b"]);
}

#[tokio::test]
async fn a_send_the_server_already_released_comes_back_in_place() {
    let stub = Stub::start(|seen, _| match seen.method.as_str() {
        "DELETE" => crate::stub::error("409 Conflict", "already_released"),
        _ => json("200 OK", LIST),
    })
    .await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    load(&core, ACCOUNT).await;
    let err = cancel(&core, ACCOUNT, "b").await.expect_err("refused");
    assert_eq!(err.status(), Some(409));
    assert_eq!(ids(&core), ["a", "b", "c"]);
}

async fn list_hits(stub: &Stub, n: usize) -> usize {
    for _ in 0..200 {
        if stub.hits("/v1/scheduled-sends") >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stub.hits("/v1/scheduled-sends")
}

#[tokio::test]
async fn sends_that_could_not_open_load_again_after_the_account_keys_change() {
    let stub = Stub::start(|_, _| json("200 OK", LIST)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    load(&core, ACCOUNT).await;
    reopen(&core, ACCOUNT);
    assert_eq!(list_hits(&stub, 2).await, 2);
}

#[tokio::test]
async fn an_empty_list_does_not_load_again_after_the_account_keys_change() {
    let stub = Stub::start(|_, _| json("200 OK", r#"{"items":[]}"#)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    load(&core, ACCOUNT).await;
    reopen(&core, ACCOUNT);
    assert_eq!(list_hits(&stub, 2).await, 1);
}
