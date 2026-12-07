use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::*;
use crate::stub::{ACCOUNT, Stub, error, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WebFacts {
    unlocked: bool,
    restorable: bool,
    session_lost: bool,
    probe: String,
    counts_loaded: bool,
}

#[derive(Deserialize)]
struct Case {
    facts: WebFacts,
    readiness: String,
}

fn probe_from(name: &str) -> Probe {
    match name {
        "idle" => Probe::Idle,
        "pending" => Probe::Pending,
        "ok" => Probe::Ok,
        "failed" => Probe::Failed,
        other => panic!("unknown probe {other}"),
    }
}

fn readiness_from(name: &str) -> Readiness {
    match name {
        "ready" => Readiness::Ready,
        "syncing" => Readiness::Syncing,
        "locked" => Readiness::Locked,
        "expired" => Readiness::Expired,
        "unavailable" => Readiness::Unavailable,
        other => panic!("unknown readiness {other}"),
    }
}

#[test]
fn readiness_matches_the_web_for_every_combination() {
    let cases: Vec<Case> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/readiness/cases.json"
    )))
    .expect("readiness fixtures");
    assert_eq!(cases.len(), 64);
    for case in cases {
        let facts = Facts {
            unlocked: case.facts.unlocked,
            restorable: case.facts.restorable,
            session_lost: case.facts.session_lost,
            probe: probe_from(&case.facts.probe),
            counts_loaded: case.facts.counts_loaded,
        };
        assert_eq!(
            readiness_of(&facts),
            readiness_from(&case.readiness),
            "{facts:?}"
        );
    }
}

#[test]
fn an_account_is_due_until_a_probe_succeeds_and_again_after_a_minute() {
    let tracker = Tracker::default();
    let now = Instant::now();
    assert!(tracker.is_due(ACCOUNT, now, false));
    tracker.settle(ACCOUNT, Some(Ok(())), now);
    assert!(!tracker.is_due(ACCOUNT, now + Duration::from_secs(59), false));
    assert!(tracker.is_due(ACCOUNT, now + Duration::from_secs(59), true));
    assert!(tracker.is_due(ACCOUNT, now + FRESH + Duration::from_millis(1), false));
}

#[test]
fn a_failed_probe_is_always_due() {
    let tracker = Tracker::default();
    let now = Instant::now();
    tracker.settle(ACCOUNT, Some(Ok(())), now);
    tracker.settle(ACCOUNT, Some(Err(())), now);
    assert_eq!(tracker.probe_of(ACCOUNT), Probe::Failed);
    assert!(tracker.is_due(ACCOUNT, now, false));
}

#[test]
fn only_one_probe_runs_per_account_at_a_time() {
    let tracker = Tracker::default();
    assert!(tracker.begin(ACCOUNT));
    assert!(!tracker.begin(ACCOUNT));
    tracker.settle(ACCOUNT, None, Instant::now());
    assert_eq!(tracker.probe_of(ACCOUNT), Probe::Idle);
    assert!(tracker.begin(ACCOUNT));
}

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

#[tokio::test]
async fn a_successful_probe_loads_thread_counts() {
    let stub = Stub::start(|s, _| match s.path.as_str() {
        "/v1/messages/counts?unit=threads" => json(
            "200 OK",
            r#"{"inbox":3,"starred":1,"spam":0,"snoozed":0,"drafts":2,"folders":{"f1":{"direct":1,"subtree":2}},"labels":{}}"#,
        ),
        _ => json("200 OK", "{}"),
    })
    .await;
    let core = core_with(&stub).await;
    probe_one(&core, ACCOUNT.to_owned(), true).await;
    assert_eq!(core.readiness().probe_of(ACCOUNT), Probe::Ok);
    let counts = core.counts().data(ACCOUNT).expect("counts");
    assert_eq!(counts.inbox, 3);
    assert_eq!(counts.folders["f1"].subtree, 2);
    let seen = stub.requests();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/v1/messages/counts?unit=threads");
}

#[tokio::test]
async fn a_probe_that_joins_a_running_counts_load_still_counts_as_fresh() {
    let stub = Stub::start_async(|seen, _| {
        let path = seen.path.clone();
        Box::pin(async move {
            if path == "/v1/messages/counts?unit=threads" {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            json(
                "200 OK",
                r#"{"inbox":1,"starred":0,"spam":0,"snoozed":0,"drafts":0,"folders":{},"labels":{}}"#,
            )
        })
    })
    .await;
    let core = core_with(&stub).await;
    let loading = {
        let core = core.clone();
        tokio::spawn(async move { crate::counts::load(&core, ACCOUNT).await })
    };
    tokio::time::sleep(Duration::from_millis(30)).await;
    probe_one(&core, ACCOUNT.to_owned(), true).await;
    loading.await.expect("counts load");
    assert_eq!(core.readiness().probe_of(ACCOUNT), Probe::Ok);
    assert!(!core.readiness().is_due(ACCOUNT, Instant::now(), false));
}

#[tokio::test]
async fn a_server_failure_marks_the_account_unavailable() {
    let stub = Stub::start(|_, _| error("500 Internal Server Error", "internal")).await;
    let core = core_with(&stub).await;
    probe_one(&core, ACCOUNT.to_owned(), true).await;
    assert_eq!(core.readiness().probe_of(ACCOUNT), Probe::Failed);
    assert_eq!(core.counts().data(ACCOUNT), None);
}

#[tokio::test]
async fn a_locked_account_without_a_saved_session_is_not_probed() {
    let stub = Stub::start(|_, _| json("200 OK", "{}")).await;
    let core = core_with(&stub).await;
    probe_one(&core, ACCOUNT.to_owned(), false).await;
    assert_eq!(core.readiness().probe_of(ACCOUNT), Probe::Idle);
    assert!(stub.requests().is_empty());
}

#[tokio::test]
async fn a_lost_session_ends_the_probe_without_marking_it_failed() {
    let stub = Stub::start(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => error("401 Unauthorized", "invalid_refresh_token"),
        _ => error("401 Unauthorized", "unauthorized"),
    })
    .await;
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    probe_one(&core, ACCOUNT.to_owned(), true).await;
    assert!(core.auth().is_lost(ACCOUNT));
    assert_eq!(core.readiness().probe_of(ACCOUNT), Probe::Idle);
}
