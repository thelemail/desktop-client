use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::stub::{ACCOUNT, Stub, error, json};

const BODY: &str = r#"{"inbox":3,"starred":1,"spam":2,"snoozed":4,"drafts":5,"folders":{"f1":{"direct":1,"subtree":6}},"labels":{"l1":{"direct":0,"subtree":2}}}"#;

fn sample() -> MailboxCounts {
    serde_json::from_str(BODY).expect("counts")
}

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
fn counts_round_trip_through_snapshot_rows() {
    assert_eq!(from_rows(&to_rows(&sample())), Some(sample()));
}

#[test]
fn rows_without_an_inbox_are_not_a_snapshot() {
    assert_eq!(from_rows(&[CountRow::new("scheduled", 2, 0)]), None);
    assert_eq!(from_rows(&[]), None);
}

#[tokio::test]
async fn a_load_fills_the_resource_and_saves_a_snapshot() {
    let stub = Stub::start(|_, _| json("200 OK", BODY)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    let mut events = core.subscribe();
    assert_eq!(load(&core, ACCOUNT).await, Some(Ok(())));
    assert_eq!(core.counts().get(ACCOUNT), Resource::Loaded(sample()));
    assert!(matches!(
        events.try_recv(),
        Ok(CoreEvent::CountsChanged { account_id }) if account_id == ACCOUNT
    ));
    assert_eq!(from_rows(&snapshot(&core, ACCOUNT)), Some(sample()));
}

#[tokio::test]
async fn a_snapshot_seeds_a_cold_start_and_a_load_refreshes_it() {
    let stub = Stub::start(|_, _| json("200 OK", BODY)).await;
    let core = core_with(&stub).await;
    open_mirror(&core);
    let old = MailboxCounts {
        inbox: 9,
        ..MailboxCounts::default()
    };
    restore(&core, ACCOUNT, &to_rows(&old));
    assert_eq!(core.counts().get(ACCOUNT), Resource::Loaded(old));
    load(&core, ACCOUNT).await;
    assert_eq!(core.counts().data(ACCOUNT), Some(sample()));
}

#[tokio::test]
async fn a_failed_load_keeps_the_counts_already_shown() {
    let stub = Stub::start(|_, hits| {
        if hits == 1 {
            json("200 OK", BODY)
        } else {
            error("500 Internal Server Error", "internal")
        }
    })
    .await;
    let core = core_with(&stub).await;
    load(&core, ACCOUNT).await;
    assert!(matches!(load(&core, ACCOUNT).await, Some(Err(_))));
    let value = core.counts().get(ACCOUNT);
    assert_eq!(value.data(), Some(&sample()));
    assert!(value.error().is_some());
}

#[tokio::test]
async fn a_refresh_waits_until_something_asked_for_counts() {
    let stub = Stub::start(|_, _| json("200 OK", BODY)).await;
    let core = core_with(&stub).await;
    refresh(&core, ACCOUNT);
    tokio::task::yield_now().await;
    assert!(stub.requests().is_empty());
    assert_eq!(core.counts().get(ACCOUNT), Resource::NotLoaded);
}
