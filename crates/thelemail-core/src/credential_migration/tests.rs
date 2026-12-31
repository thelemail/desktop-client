use super::*;
use crate::migration_server::{Behaviour, GOOD_CODE, Opened, opened};

const FRESH: &str = "an entirely different passphrase";

fn fresh() -> Zeroizing<String> {
    Zeroizing::new(FRESH.to_owned())
}

async fn change(o: &Opened) -> Result<Outcome, ChangeError> {
    change_password(&o.core, &o.account_id, &fresh(), &|_| {}).await
}

fn hits(o: &Opened, end: &str) -> usize {
    o.stub
        .requests()
        .iter()
        .filter(|s| s.path.ends_with(end))
        .count()
}

async fn target_opens(o: &Opened) -> bool {
    let ks = o.core.keystore();
    let start = ks
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: FRESH.to_owned(),
            email: None,
            recovery: false,
        })
        .await
        .expect("start");
    let ke2 = o
        .server
        .sign_in(&o.server.staged_record(), &start.ke1.into());
    let finished = ks
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: start.operation_id.clone(),
            account_id: o.account_id.clone(),
            ke2,
            recovery: false,
        })
        .await;
    ks.abandon(&start.operation_id);
    matches!(finished, OpaqueFinishAuthResponse::Ok { .. })
}

#[tokio::test]
async fn a_password_change_publishes_its_own_head() {
    let o = opened(Behaviour::default()).await;
    let steps = Mutex::new(Vec::new());
    let outcome = change_password(&o.core, &o.account_id, &fresh(), &|step| {
        steps.lock().unwrap().push(step);
    })
    .await;
    assert!(matches!(outcome, Ok(Outcome::Complete)), "{outcome:?}");
    assert_eq!(
        *steps.lock().unwrap(),
        [Step::Staging, Step::Proving, Step::Activating]
    );
    assert_eq!(o.server.migration_state(), "active");
    assert_eq!(o.server.state_revision(), 3);
    let head = o.server.head();
    assert_eq!(head["authEpoch"], 2);
    assert_eq!(head["observedSessionEpoch"], 2);
    assert!(head["migrationId"].is_string());
    let mark = productkeys::accepted(o.core.mirror(), &o.account_id).expect("mark");
    assert_eq!(mark.expect("kept")["stateRevision"], 3);
    assert!(target_opens(&o).await);
    assert!(o.core.credentials().read(&o.account_id).is_none());
}

#[tokio::test]
async fn an_unchanged_account_publishes_no_second_head() {
    let o = opened(Behaviour::default()).await;
    productkeys::require_confirmed(&o.core, &o.account_id)
        .await
        .expect("confirmed");
    o.server.hold_head(1);
    successor::ensure_current(&o.core, &o.account_id)
        .await
        .expect("published");
    assert_eq!(o.server.state_revision(), 2);
    successor::ensure_current(&o.core, &o.account_id)
        .await
        .expect("current");
    assert_eq!(hits(&o, "/crypto-state/heads"), 1);
}

async fn headless(before: serde_json::Value) -> Opened {
    let o = opened(Behaviour::default()).await;
    o.server.drop_head(before);
    o
}

#[tokio::test]
async fn an_account_without_a_head_gets_one_it_can_read() {
    let previous = serde_json::json!({"version": 1, "headHash": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="});
    for before in [serde_json::Value::Null, previous] {
        let o = headless(before.clone()).await;
        assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(true));
        assert_eq!(o.server.state_revision(), 2);
        assert_eq!(
            o.server.head()["previousHeadHash"].is_null(),
            before.is_null()
        );
        assert!(o.server.foreign_uploads() > 0);
        let mark = productkeys::accepted(o.core.mirror(), &o.account_id).expect("mark");
        assert_eq!(mark.expect("kept")["stateRevision"], 2);
        productkeys::require_confirmed(&o.core, &o.account_id)
            .await
            .expect("the new head reads back");
        assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(true));
        assert_eq!(hits(&o, "/crypto-state/heads"), 1);
        let changed = change(&o).await;
        assert!(matches!(changed, Ok(Outcome::Complete)), "{changed:?}");
    }
}

#[tokio::test]
async fn a_first_head_with_a_lost_answer_is_kept() {
    let o = headless(serde_json::Value::Null).await;
    o.server.behave(|b| b.lost_head = true);
    assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(true));
    let mark = productkeys::accepted(o.core.mirror(), &o.account_id).expect("mark");
    assert_eq!(mark.expect("kept")["stateRevision"], 2);
}

#[tokio::test]
async fn the_first_head_of_another_device_wins() {
    let o = opened(Behaviour::default()).await;
    let theirs = o.server.drop_head(serde_json::Value::Null);
    o.server.behave(|b| b.rival = Some(theirs));
    assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(true));
    assert_eq!(o.server.state_revision(), 1);
    let mark = productkeys::accepted(o.core.mirror(), &o.account_id).expect("mark");
    assert!(mark.is_none());
}

#[tokio::test]
async fn no_first_head_is_made_where_the_server_does_not_take_it() {
    let o = headless(serde_json::Value::Null).await;
    o.server.features(false);
    assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(false));
    o.server.features(true);
    o.server
        .refuse(("/revisions/1", "403 Forbidden", "auth_origin_required"));
    assert_eq!(ensure_head(&o.core, &o.account_id).await, Ok(false));
    o.server.refuse((
        "/crypto-state/heads",
        "500 Internal Server Error",
        "internal",
    ));
    assert_eq!(
        ensure_head(&o.core, &o.account_id).await,
        Err(ChangeError::Server)
    );
    assert_eq!(o.server.state_revision(), 1);
}

#[tokio::test]
async fn an_account_whose_head_is_gone_gets_no_new_one() {
    let o = opened(Behaviour::default()).await;
    productkeys::require_confirmed(&o.core, &o.account_id)
        .await
        .expect("confirmed");
    o.server.drop_head(serde_json::Value::Null);
    assert_eq!(
        ensure_head(&o.core, &o.account_id).await,
        Err(ChangeError::Head(Blocked::Refused))
    );
    assert_eq!(hits(&o, "/crypto-state/heads"), 0);
}

#[tokio::test]
async fn corrupted_staged_bytes_leave_the_old_password_in_place() {
    for field in ["wrappedMasterKey", "opaqueRecord", "head", "headMac"] {
        let o = opened(Behaviour {
            corrupt: Some(field),
            ..Behaviour::default()
        })
        .await;
        assert_eq!(
            change(&o).await.err(),
            Some(ChangeError::Rejected),
            "{field}"
        );
        assert_eq!(o.server.migration_state(), "abandoned", "{field}");
        assert_eq!(hits(&o, "/activate"), 0, "{field}");
        assert_eq!(o.server.state_revision(), 2, "{field}");
        assert!(o.core.credentials().read(&o.account_id).is_none());
    }
}

#[tokio::test]
async fn a_lost_activation_answer_is_asked_again() {
    let o = opened(Behaviour {
        lost_activations: 1,
        ..Behaviour::default()
    })
    .await;
    assert!(matches!(change(&o).await, Ok(Outcome::Complete)));
    assert_eq!(hits(&o, "/activate"), 2);
    assert_eq!(hits(&o, "/cancel"), 0);
}

#[tokio::test]
async fn an_unconfirmed_activation_is_never_cancelled_and_resolves_by_status() {
    let o = opened(Behaviour {
        lost_activations: RESEND_ATTEMPTS as usize,
        ..Behaviour::default()
    })
    .await;
    assert_eq!(change(&o).await.err(), Some(ChangeError::Unconfirmed));
    assert_eq!(hits(&o, "/cancel"), 0);
    let resumed = resume(&o.core, &o.account_id).await.expect("status");
    assert_eq!(resumed, Some(MigrationKind::PasswordChange));
    assert_eq!(resume(&o.core, &o.account_id).await, Ok(None));
}

#[tokio::test]
async fn a_refused_step_abandons_the_change() {
    for (step, status, code, expected) in [
        (
            "/stage",
            "409 Conflict",
            "credential_migration_stale",
            ChangeError::Expired,
        ),
        (
            "/prove",
            "422 Unprocessable Entity",
            "credential_proof_invalid",
            ChangeError::Rejected,
        ),
        (
            "/activate",
            "409 Conflict",
            "credential_migration_stale",
            ChangeError::Expired,
        ),
    ] {
        let o = opened(Behaviour {
            refuse: Some((step, status, code)),
            ..Behaviour::default()
        })
        .await;
        assert_eq!(change(&o).await.err(), Some(expected), "{step}");
        assert_eq!(o.server.migration_state(), "abandoned", "{step}");
        assert_eq!(o.server.state_revision(), 2, "{step}");
    }
}

#[tokio::test]
async fn a_second_factor_guards_the_new_password() {
    let o = opened(Behaviour {
        two_factor: true,
        ..Behaviour::default()
    })
    .await;
    let Ok(Outcome::TwoFactor(pending)) = change(&o).await else {
        panic!("expected a second factor");
    };
    assert_eq!(hits(&o, "/staged-state"), 0);
    assert_eq!(
        pending.confirm_code(CodeKind::Totp, "000000").await.err(),
        Some(CodeError::Rejected)
    );
    let target = pending
        .confirm_code(CodeKind::Totp, GOOD_CODE)
        .await
        .expect("target proof");
    pending.complete(target, &|_| {}).await.expect("activated");
    assert_eq!(o.server.migration_state(), "active");
    assert!(target_opens(&o).await);
}

#[tokio::test]
async fn walking_away_from_the_second_factor_cancels() {
    let o = opened(Behaviour {
        two_factor: true,
        ..Behaviour::default()
    })
    .await;
    let Ok(Outcome::TwoFactor(pending)) = change(&o).await else {
        panic!("expected a second factor");
    };
    pending.abandon().await;
    assert_eq!(o.server.migration_state(), "abandoned");
    assert_eq!(o.server.state_revision(), 2);
}

#[test]
fn only_transient_failures_offer_a_retry() {
    for err in [
        ChangeError::Head(Blocked::Held),
        ChangeError::RateLimited,
        ChangeError::Server,
    ] {
        assert!(err.retryable(), "{err:?}");
    }
    for err in [
        ChangeError::Locked,
        ChangeError::Expired,
        ChangeError::Rejected,
        ChangeError::Unconfirmed,
    ] {
        assert!(!err.retryable(), "{err:?}");
    }
}
