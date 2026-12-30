use super::offline::{self, OfflineError};
use super::*;
use crate::guard::{Stage, Verdict};
use crate::migration_server::{Behaviour, GOOD_CODE, Opened, adopt_store, opened};

const EMAIL: &str = "nora@thelemail.test";
const NEW_PASSWORD: &str = "another sturdy passphrase entirely";
const KIT: &str = "6f0f9a52-7a0b-4c1b-9d0e-3a5d3a7f1c11";
const WORDS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";
const OTHER: &str = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo vote";

fn secret(value: &str) -> Zeroizing<String> {
    Zeroizing::new(value.to_owned())
}

fn idle() -> watch::Receiver<bool> {
    watch::channel(false).1
}

async fn enrolled(behaviour: Behaviour) -> Opened {
    let o = opened(behaviour).await;
    offline::enroll(&o.core, &o.account_id, KIT, &secret(WORDS))
        .await
        .expect("enrolled");
    o
}

fn stranger(o: &Opened) -> Arc<Core> {
    o.core.keystore().clear(&o.account_id);
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(o.stub.config()).expect("net"),
    ));
    adopt_store(&core, &o.account_id);
    core
}

async fn unlocked(core: &Arc<Core>) -> Ready {
    match verify_phrase(core, EMAIL, &secret(WORDS), idle()).await {
        Ok(Outcome::Unlocked(ready)) => ready,
        Ok(Outcome::TwoFactor(_)) => panic!("unexpected second factor"),
        Err(err) => panic!("expected the words to unlock: {err}"),
    }
}

fn hits(o: &Opened, end: &str) -> usize {
    let requests = o.stub.requests();
    requests.iter().filter(|s| s.path.ends_with(end)).count()
}

async fn new_password_opens(o: &Opened, core: &Arc<Core>) -> bool {
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: NEW_PASSWORD.to_owned(),
            email: None,
            recovery: false,
        })
        .await
        .expect("start");
    let ke2 = o
        .server
        .sign_in(&o.server.staged_record(), &start.ke1.into());
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: start.operation_id.clone(),
            account_id: o.account_id.clone(),
            ke2,
            recovery: false,
        })
        .await;
    core.keystore().abandon(&start.operation_id);
    matches!(finished, OpaqueFinishAuthResponse::Ok { .. })
}

#[tokio::test]
async fn kit_words_reset_the_password_and_publish_the_head() {
    let o = enrolled(Behaviour::default()).await;
    assert_eq!(o.server.recovery_epoch(), 1);
    assert!(o.core.credentials().read(&o.account_id).is_none());
    let revision = o.server.state_revision();

    let core = stranger(&o);
    let ready = unlocked(&core).await;
    assert_eq!(ready.email(), EMAIL);
    let steps = std::sync::Mutex::new(Vec::new());
    let email = reset_password(ready, &secret(NEW_PASSWORD), &|step| {
        steps.lock().unwrap().push(step);
    })
    .await
    .expect("reset");
    assert_eq!(email, EMAIL);
    assert_eq!(
        *steps.lock().unwrap(),
        [Step::Staging, Step::Proving, Step::Activating]
    );
    assert_eq!(o.server.state_revision(), revision + 1);
    let head = o.server.head();
    assert_eq!(head["recoveryEpoch"], 2);
    assert_eq!(
        head["credentialDescriptorHashes"].as_array().unwrap().len(),
        1
    );
    assert!(new_password_opens(&o, &core).await);
    assert!(core.keystore().saved_keys(&o.account_id).is_none());
    assert!(
        !o.stub
            .requests()
            .iter()
            .any(|s| s.body.contains("abandon abandon"))
    );
}

#[tokio::test]
async fn keys_that_do_not_open_leave_the_head_for_sign_in() {
    let o = enrolled(Behaviour {
        hidden_keys: true,
        ..Behaviour::default()
    })
    .await;
    let revision = o.server.state_revision();
    let core = stranger(&o);
    let ready = unlocked(&core).await;
    reset_password(ready, &secret(NEW_PASSWORD), &|_| {})
        .await
        .expect("reset");
    assert_eq!(o.server.state_revision(), revision);
    assert!(new_password_opens(&o, &core).await);
}

#[tokio::test]
async fn a_new_kit_replaces_the_words_before_it() {
    let o = enrolled(Behaviour::default()).await;
    let kit = "0b1c2d3e-4f50-4a61-8b72-9c83ad94be05";
    offline::enroll(&o.core, &o.account_id, kit, &secret(OTHER))
        .await
        .expect("replaced");
    assert_eq!(o.server.recovery_epoch(), 2);
    let core = stranger(&o);
    let old = verify_phrase(&core, EMAIL, &secret(WORDS), idle()).await;
    assert_eq!(old.err(), Some(RecoveryError::WrongPhrase));
    let new = verify_phrase(&core, EMAIL, &secret(OTHER), idle()).await;
    assert!(matches!(new, Ok(Outcome::Unlocked(_))));
}

#[tokio::test]
async fn wrong_words_never_reach_completion() {
    let o = enrolled(Behaviour::default()).await;
    let core = stranger(&o);
    let err = verify_phrase(&core, EMAIL, &secret(OTHER), idle())
        .await
        .err();
    assert_eq!(err, Some(RecoveryError::WrongPhrase));
    assert_eq!(hits(&o, "/v2/complete"), 0);
}

#[tokio::test]
async fn a_bad_checksum_is_refused_before_any_request() {
    let o = opened(Behaviour::default()).await;
    let phrase = secret(&WORDS.replace("art", "about"));
    let err = verify_phrase(&o.core, EMAIL, &phrase, idle()).await.err();
    assert_eq!(err, Some(RecoveryError::WrongPhrase));
    assert_eq!(hits(&o, "/v2/init"), 0);
}

#[tokio::test]
async fn a_second_factor_comes_between_the_words_and_the_reset() {
    let o = enrolled(Behaviour {
        recovery_two_factor: true,
        ..Behaviour::default()
    })
    .await;
    let core = stranger(&o);
    let Ok(Outcome::TwoFactor(mut pending)) =
        verify_phrase(&core, EMAIL, &secret(WORDS), idle()).await
    else {
        panic!("expected a second factor");
    };
    assert_eq!(
        pending.methods(),
        [TwoFactorMethod::Totp, TwoFactorMethod::BackupCode]
    );
    assert_eq!(
        verify_two_factor(&mut pending, CodeKind::Totp, "000000")
            .await
            .err(),
        Some(RecoveryError::CodeRejected)
    );
    let ready = verify_two_factor(&mut pending, CodeKind::Totp, &format!(" {GOOD_CODE} "))
        .await
        .expect("second factor");
    reset_password(ready, &secret(NEW_PASSWORD), &|_| {})
        .await
        .expect("reset");
}

#[tokio::test]
async fn five_wrong_codes_end_the_challenge() {
    let o = enrolled(Behaviour {
        recovery_two_factor: true,
        ..Behaviour::default()
    })
    .await;
    let core = stranger(&o);
    let Ok(Outcome::TwoFactor(mut pending)) =
        verify_phrase(&core, EMAIL, &secret(WORDS), idle()).await
    else {
        panic!("expected a second factor");
    };
    for attempt in 1..=MAX_CODE_FAILURES {
        let err = verify_two_factor(&mut pending, CodeKind::Backup, "abcd-efgh")
            .await
            .err();
        let expected = if attempt < MAX_CODE_FAILURES {
            RecoveryError::CodeRejected
        } else {
            RecoveryError::ChallengeExpired
        };
        assert_eq!(err, Some(expected));
    }
    assert!(pending.is_spent());
    let requests = o.stub.requests();
    let last = requests
        .iter()
        .rev()
        .find(|s| s.path == "/v1/auth/2fa/backup-code/verify")
        .unwrap();
    assert!(last.body.contains("ABCD-EFGH"));
}

#[tokio::test]
async fn reset_refusals_are_told_apart() {
    for (step, status, code, expected) in [
        (
            "/from-recovery",
            "401 Unauthorized",
            "invalid_credentials",
            RecoveryError::ResetExpired,
        ),
        (
            "/stage",
            "422 Unprocessable Entity",
            "validation_failed",
            RecoveryError::ResetFailed,
        ),
        (
            "/activate",
            "502 Bad Gateway",
            "bad_gateway",
            RecoveryError::ResetUnconfirmed,
        ),
    ] {
        let o = enrolled(Behaviour::default()).await;
        let core = stranger(&o);
        let ready = unlocked(&core).await;
        o.server.refuse((step, status, code));
        let err = reset_password(ready, &secret(NEW_PASSWORD), &|_| {})
            .await
            .err();
        assert_eq!(err, Some(expected), "{step}");
        assert_eq!(hits(&o, "/cancel"), 0, "{step}");
        assert!(core.keystore().saved_keys(&o.account_id).is_none());
    }
}

#[tokio::test]
async fn settling_a_kit_lifts_the_gate_before_any_refetch() {
    let o = opened(Behaviour::default()).await;
    o.core.accounts().add(&o.account_id, EMAIL);
    o.core.accounts().set_verdict(
        &o.account_id,
        Verdict {
            deletion_pending: false,
            stage: Stage::Active,
            entitled: Some(true),
            recovery_enabled: Some(false),
        },
    );
    crate::account::load_profile(&o.core, &o.account_id).await;
    let enabled = || {
        let verdict = o
            .core
            .accounts()
            .by_id(&o.account_id)
            .and_then(|r| r.verdict)
            .and_then(|v| v.recovery_enabled);
        let profile = o.core.account().profile(&o.account_id);
        (verdict, profile.data().and_then(|me| me.recovery_enabled))
    };
    o.server.refuse((
        "/recovery-enrolment",
        "403 Forbidden",
        "reauthentication_required",
    ));
    let refused = offline::enroll(&o.core, &o.account_id, KIT, &secret(WORDS)).await;
    assert_eq!(refused, Err(OfflineError::ConfirmNeeded));
    assert_eq!(enabled(), (Some(false), Some(false)));

    o.server.allow();
    offline::enroll(&o.core, &o.account_id, KIT, &secret(WORDS))
        .await
        .expect("enrolled");
    assert_eq!(enabled(), (Some(false), Some(false)));

    mark_enabled(&o.core, &o.account_id);
    assert_eq!(enabled(), (Some(true), Some(true)));
    assert_eq!(o.stub.hits("/v1/me"), 1);
}

#[tokio::test]
async fn an_enrolment_whose_answer_was_lost_is_not_repeated() {
    let o = opened(Behaviour {
        lost_activations: 3,
        ..Behaviour::default()
    })
    .await;
    let lost = offline::enroll(&o.core, &o.account_id, KIT, &secret(WORDS)).await;
    assert_eq!(
        lost,
        Err(OfflineError::Credential(ChangeError::Unconfirmed))
    );
    offline::enroll(&o.core, &o.account_id, KIT, &secret(WORDS))
        .await
        .expect("already active");
    assert_eq!(hits(&o, "/recovery-enrolment"), 1);
    assert_eq!(o.server.recovery_epoch(), 1);
}
