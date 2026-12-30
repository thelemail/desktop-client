use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use thelemail_keystore::{
    OpaqueFinalizeRegisterArgs, OpaqueFinishRegistrationArgs, OpaqueStartRegistrationArgs,
};

use super::*;
use crate::guard::{Stage, Verdict};
use crate::opaque_server::Server;
use crate::signin::{self, Credentials};
use crate::stub::{Seen, Stub, error, json as reply, no_content};

const EMAIL: &str = "nora@thelemail.test";
const PASSWORD: &str = "a long and sturdy passphrase";
const NEW_PASSWORD: &str = "another sturdy passphrase entirely";

#[derive(Default)]
struct State {
    account: String,
    login_record: String,
    login_wrapped: String,
    master_key_id: String,
    encrypted_private_key: String,
    recovery_record: String,
    recovery_wrapped: String,
}

type Extra = dyn Fn(&Seen, usize) -> Option<String> + Send + Sync;

struct Fixture {
    account: String,
    owner: Arc<Core>,
    stub: Stub,
    state: Arc<Mutex<State>>,
}

fn body(seen: &Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap_or(Value::Null)
}

fn me(account: &str, recovery: bool) -> String {
    json!({
        "accountId": account, "email": EMAIL, "fullName": "Nora", "status": "active",
        "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1, "recoveryEnabled": recovery
    })
    .to_string()
}

fn route(server: &Server, state: &Mutex<State>, seen: &Seen) -> String {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let request = body(seen);
    let account = state.lock().unwrap().account.clone();
    let account = account.as_str();
    match seen.path.as_str() {
        "/v1/me" => reply("200 OK", &me(account, false)),
        "/v1/me/product-keys/app" => reply("200 OK", r#"{"head":null}"#),
        "/v1/auth/recovery/opaque/registration-init" => {
            let response = server.ask(json!({
                "op": "register", "accountId": account,
                "message": request["registrationRequest"], "recovery": true
            }));
            reply(
                "200 OK",
                &json!({"registrationResponse": response}).to_string(),
            )
        }
        "/v1/auth/recovery/setup-opaque" => {
            let mut state = state.lock().unwrap();
            state.recovery_record = s(&request, "opaqueRecord");
            state.recovery_wrapped = s(&request, "wrappedMasterKey");
            no_content()
        }
        "/v1/auth/recovery/opaque/init" => {
            let record = state.lock().unwrap().recovery_record.clone();
            let ke2 = server.ask(json!({
                "op": "login", "accountId": account, "message": request["ke1"],
                "record": record, "recovery": true
            }));
            reply(
                "200 OK",
                &json!({"challengeId": "r1", "accountId": account, "ke2": ke2, "challengeTtlSeconds": 60}).to_string(),
            )
        }
        "/v1/auth/recovery/opaque/complete" | "/v1/auth/2fa/totp/verify" => {
            let state = state.lock().unwrap();
            reply(
                "200 OK",
                &json!({
                    "scope": "recovery", "accountId": account,
                    "encryptedPrivateKey": state.encrypted_private_key,
                    "wrappedMasterKey": state.recovery_wrapped,
                    "opaqueParamsVersion": 1, "resetToken": "reset-1", "resetTokenExpiresInSeconds": 600
                })
                .to_string(),
            )
        }
        "/v1/auth/recovery/reset-opaque/registration-init" => {
            let response = server.ask(json!({
                "op": "register", "accountId": account,
                "message": request["registrationRequest"], "recovery": false
            }));
            reply(
                "200 OK",
                &json!({"registrationResponse": response}).to_string(),
            )
        }
        "/v1/auth/recovery/reset-opaque" => {
            let mut state = state.lock().unwrap();
            state.login_record = s(&request, "opaqueRecord");
            state.login_wrapped = s(&request, "wrappedMasterKey");
            no_content()
        }
        "/v1/auth/login/init" => {
            let record = state.lock().unwrap().login_record.clone();
            let ke2 = server.ask(json!({
                "op": "login", "accountId": account, "message": request["ke1"],
                "record": record, "recovery": false
            }));
            reply(
                "200 OK",
                &json!({"challengeId": "c1", "challengeTtlSeconds": 60, "accountId": account, "ke2": ke2}).to_string(),
            )
        }
        "/v1/auth/login/complete" => {
            let state = state.lock().unwrap();
            reply(
                "200 OK",
                &json!({
                    "accessToken": "access", "tokenType": "Bearer", "expiresInSeconds": 900,
                    "accountId": account, "csrfToken": "csrf",
                    "encryptedPrivateKey": state.encrypted_private_key,
                    "wrappedMasterKey": state.login_wrapped,
                    "masterKeyId": state.master_key_id, "opaqueParamsVersion": 1
                })
                .to_string(),
            )
        }
        _ => error("404 Not Found", "not_found"),
    }
}

async fn fixture(
    extra: impl Fn(&Seen, usize) -> Option<String> + Send + Sync + 'static,
) -> Fixture {
    let server = Arc::new(Server::start());
    let account = uuid::Uuid::new_v4().to_string();
    let state = Arc::new(Mutex::new(State {
        account: account.clone(),
        ..State::default()
    }));
    let extra: Arc<Extra> = Arc::new(extra);
    let answering = server.clone();
    let routed = state.clone();
    let stub = Stub::start(move |seen, hit| {
        extra(seen, hit).unwrap_or_else(|| route(&answering, &routed, seen))
    })
    .await;
    let owner = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    let ks = owner.keystore();
    let start = ks
        .opaque_start_registration(OpaqueStartRegistrationArgs {
            email: EMAIL.to_owned(),
            password: PASSWORD.to_owned(),
        })
        .await
        .expect("registration start");
    let response = server.ask(json!({
        "op": "register", "accountId": account,
        "message": start.registration_request, "recovery": false
    }));
    let finished = serde_json::to_value(
        ks.opaque_finish_registration(
            OpaqueFinishRegistrationArgs {
                operation_id: start.operation_id.clone(),
                account_id: account.clone(),
                registration_response: response,
            },
            0,
        )
        .await,
    )
    .unwrap();
    assert_eq!(finished["ok"], true, "{finished}");
    ks.opaque_finalize_register(OpaqueFinalizeRegisterArgs {
        operation_id: start.operation_id,
        account_id: account.clone(),
    });
    {
        let s = |k: &str| finished[k].as_str().unwrap().to_owned();
        let mut st = state.lock().unwrap();
        st.login_record = s("opaqueRecord");
        st.login_wrapped = s("wrappedMasterKey");
        st.master_key_id = s("masterKeyId");
        st.encrypted_private_key = s("encryptedPrivateKey");
    }
    owner
        .auth()
        .adopt(&account, "access", Duration::from_secs(900), Some("csrf"));
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    thelemail_store::migrations::migrate(&conn).unwrap();
    owner.mirror().adopt_connection(&account, conn).unwrap();
    Fixture {
        account,
        owner,
        stub,
        state,
    }
}

impl Fixture {
    fn stranger(&self) -> Arc<Core> {
        Arc::new(Core::with_net(
            thelemail_api::Net::new(self.stub.config()).expect("net"),
        ))
    }

    async fn enrolled(&self) -> Setup {
        let setup = setup_start(&self.owner, &self.account)
            .await
            .expect("setup");
        setup_commit(&self.owner, &setup).await.expect("commit");
        setup
    }
}

fn idle() -> watch::Receiver<bool> {
    watch::channel(false).1
}

fn wrong_phrase(right: &Zeroizing<String>) -> Zeroizing<String> {
    let candidate = Zeroizing::new(
        "legal winner thank year wave sausage worth useful legal winner thank yellow".to_owned(),
    );
    if *candidate == **right {
        Zeroizing::new(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
                .to_owned(),
        )
    } else {
        candidate
    }
}

async fn sign_in(core: &Arc<Core>, password: &str) -> bool {
    matches!(
        signin::sign_in(
            core,
            &Credentials {
                email: EMAIL.to_owned(),
                password: Zeroizing::new(password.to_owned()),
                remember: false,
            },
            None,
            idle(),
            &|_| {},
        )
        .await,
        Ok(signin::Outcome::SignedIn(_))
    )
}

#[tokio::test]
async fn a_phrase_resets_the_password_and_keeps_the_mailbox_key() {
    let f = fixture(|_, _| None).await;
    let setup = f.enrolled().await;
    assert_eq!(setup.words().len(), phrase::WORDS);
    assert!(phrase::is_valid(&setup.phrase(), phrase::WORDS));
    let posted = body(
        &f.stub
            .requests()
            .into_iter()
            .rev()
            .find(|s| s.path == "/v1/auth/recovery/setup-opaque")
            .unwrap(),
    );
    assert!(posted.get("phrase").is_none());
    assert!(
        !f.stub
            .requests()
            .iter()
            .any(|s| s.body.contains(setup.words()[0].as_str())
                && s.body.contains(setup.words()[1].as_str()))
    );

    let core = f.stranger();
    let Ok(Outcome::Unlocked(ready)) = verify_phrase(&core, EMAIL, &setup.phrase(), idle()).await
    else {
        panic!("expected the phrase to unlock");
    };
    assert_eq!(ready.email(), EMAIL);
    let email = reset_password(ready, &Zeroizing::new(NEW_PASSWORD.to_owned()))
        .await
        .expect("reset");
    assert_eq!(email, EMAIL);
    let reset = body(
        &f.stub
            .requests()
            .into_iter()
            .rev()
            .find(|s| s.path == "/v1/auth/recovery/reset-opaque")
            .unwrap(),
    );
    assert_eq!(reset["resetToken"], "reset-1");
    assert_eq!(
        reset["masterKeyId"],
        f.state.lock().unwrap().master_key_id.as_str()
    );

    let fresh = f.stranger();
    assert!(!sign_in(&fresh, PASSWORD).await);
    assert!(sign_in(&fresh, NEW_PASSWORD).await);
}

#[tokio::test]
async fn a_wrong_phrase_never_reaches_completion() {
    let f = fixture(|_, _| None).await;
    let setup = f.enrolled().await;
    let core = f.stranger();
    let err = verify_phrase(&core, EMAIL, &wrong_phrase(&setup.phrase()), idle())
        .await
        .err();
    assert_eq!(err, Some(RecoveryError::WrongPhrase));
    assert_eq!(f.stub.hits("/v1/auth/recovery/opaque/complete"), 0);
}

#[tokio::test]
async fn a_bad_checksum_is_refused_before_any_request() {
    let f = fixture(|_, _| None).await;
    let core = f.stranger();
    let phrase = Zeroizing::new(
        "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon"
            .to_owned(),
    );
    let err = verify_phrase(&core, EMAIL, &phrase, idle()).await.err();
    assert_eq!(err, Some(RecoveryError::WrongPhrase));
    assert_eq!(f.stub.hits("/v1/auth/recovery/opaque/init"), 0);
}

#[tokio::test]
async fn an_unknown_address_answering_without_a_key_is_legacy() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/auth/recovery/opaque/init")
            .then(|| reply("200 OK", r#"{"challengeId":"r","challengeTtlSeconds":60}"#))
    })
    .await;
    let setup = f.enrolled().await;
    let err = verify_phrase(&f.stranger(), EMAIL, &setup.phrase(), idle())
        .await
        .err();
    assert_eq!(err, Some(RecoveryError::Legacy));
}

#[tokio::test]
async fn a_second_factor_comes_between_the_phrase_and_the_reset() {
    let f = fixture(|seen, hit| match seen.path.as_str() {
        "/v1/auth/recovery/opaque/complete" => Some(reply(
            "200 OK",
            r#"{"twoFactor":{"pendingToken":"p1","expiresInSeconds":300,"methods":["totp","backupCode"]}}"#,
        )),
        "/v1/auth/2fa/totp/verify" if hit == 1 => Some(error("401 Unauthorized", "invalid_credentials")),
        _ => None,
    })
    .await;
    let setup = f.enrolled().await;
    let Ok(Outcome::TwoFactor(mut pending)) =
        verify_phrase(&f.stranger(), EMAIL, &setup.phrase(), idle()).await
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
    let ready = verify_two_factor(&mut pending, CodeKind::Totp, " 123456 ")
        .await
        .expect("second factor");
    let verify = body(
        &f.stub
            .requests()
            .into_iter()
            .rev()
            .find(|s| s.path == "/v1/auth/2fa/totp/verify")
            .unwrap(),
    );
    assert_eq!(verify, json!({"pendingToken": "p1", "code": "123456"}));
    reset_password(ready, &Zeroizing::new(NEW_PASSWORD.to_owned()))
        .await
        .expect("reset");
}

#[tokio::test]
async fn five_wrong_codes_end_the_challenge() {
    let f = fixture(|seen, _| match seen.path.as_str() {
        "/v1/auth/recovery/opaque/complete" => Some(reply(
            "200 OK",
            r#"{"twoFactor":{"pendingToken":"p1","expiresInSeconds":300,"methods":["totp"]}}"#,
        )),
        "/v1/auth/2fa/backup-code/verify" => Some(error("401 Unauthorized", "invalid_credentials")),
        _ => None,
    })
    .await;
    let setup = f.enrolled().await;
    let Ok(Outcome::TwoFactor(mut pending)) =
        verify_phrase(&f.stranger(), EMAIL, &setup.phrase(), idle()).await
    else {
        panic!("expected a second factor");
    };
    for _ in 1..MAX_CODE_FAILURES {
        assert_eq!(
            verify_two_factor(&mut pending, CodeKind::Backup, "abcd-efgh")
                .await
                .err(),
            Some(RecoveryError::CodeRejected)
        );
    }
    assert_eq!(
        verify_two_factor(&mut pending, CodeKind::Backup, "abcd-efgh")
            .await
            .err(),
        Some(RecoveryError::ChallengeExpired)
    );
    assert!(pending.is_spent());
    let last = body(
        &f.stub
            .requests()
            .into_iter()
            .rev()
            .find(|s| s.path == "/v1/auth/2fa/backup-code/verify")
            .unwrap(),
    );
    assert_eq!(last["code"], "ABCD-EFGH");
}

#[tokio::test]
async fn reset_refusals_map_to_the_web_messages() {
    for (status, code, expected) in [
        (
            "401 Unauthorized",
            "invalid_credentials",
            RecoveryError::ResetExpired,
        ),
        (
            "409 Conflict",
            "product_keys_required",
            RecoveryError::ResetFailed,
        ),
        ("409 Conflict", "conflict", RecoveryError::ResetFailed),
        (
            "500 Internal Server Error",
            "internal_error",
            RecoveryError::ResetFailed,
        ),
    ] {
        let f = fixture(move |seen, _| {
            (seen.path == "/v1/auth/recovery/reset-opaque").then(|| error(status, code))
        })
        .await;
        let setup = f.enrolled().await;
        let Ok(Outcome::Unlocked(ready)) =
            verify_phrase(&f.stranger(), EMAIL, &setup.phrase(), idle()).await
        else {
            panic!("expected the phrase to unlock");
        };
        let err = reset_password(ready, &Zeroizing::new(NEW_PASSWORD.to_owned()))
            .await
            .err();
        assert_eq!(err, Some(expected), "{status} {code}");
        assert_eq!(f.stub.hits("/v1/auth/recovery/reset-amk-rotation"), 0);
    }
}

#[tokio::test]
async fn a_paused_policy_still_lets_recovery_be_set_up() {
    let f = fixture(|_, _| None).await;
    f.owner.policy().hold(crate::policy::Standing::NeedsReset);
    f.enrolled().await;
}

#[tokio::test]
async fn committing_lifts_the_gate_before_any_refetch() {
    let f = fixture(|_, _| None).await;
    f.owner.accounts().add(&f.account, EMAIL);
    f.owner.accounts().set_verdict(
        &f.account,
        Verdict {
            deletion_pending: false,
            stage: Stage::Active,
            entitled: Some(true),
            recovery_enabled: Some(false),
        },
    );
    crate::account::load_profile(&f.owner, &f.account).await;
    let setup = setup_start(&f.owner, &f.account).await.expect("setup");
    let verdict = |core: &Core| {
        core.accounts()
            .by_id(&f.account)
            .and_then(|r| r.verdict)
            .and_then(|v| v.recovery_enabled)
    };
    assert_eq!(verdict(&f.owner), Some(false));
    setup_commit(&f.owner, &setup).await.expect("commit");
    assert_eq!(verdict(&f.owner), Some(true));
    assert_eq!(
        f.owner
            .account()
            .profile(&f.account)
            .data()
            .and_then(|me| me.recovery_enabled),
        Some(true)
    );
    assert_eq!(f.stub.hits("/v1/me"), 1);
}

#[tokio::test]
async fn a_failed_commit_keeps_the_gate() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/auth/recovery/setup-opaque")
            .then(|| error("403 Forbidden", "reauthentication_required"))
    })
    .await;
    f.owner.accounts().add(&f.account, EMAIL);
    crate::account::load_profile(&f.owner, &f.account).await;
    let setup = setup_start(&f.owner, &f.account).await.expect("setup");
    assert_eq!(
        setup_commit(&f.owner, &setup).await.err(),
        Some(SetupError::ConfirmNeeded)
    );
    assert_eq!(
        f.owner
            .account()
            .profile(&f.account)
            .data()
            .and_then(|me| me.recovery_enabled),
        Some(false)
    );
}

#[tokio::test]
async fn a_locked_vault_cannot_generate_a_phrase() {
    let f = fixture(|_, _| None).await;
    f.owner.keystore().clear(&f.account);
    assert_eq!(
        setup_start(&f.owner, &f.account).await.err(),
        Some(SetupError::Locked)
    );
    assert_eq!(f.stub.hits("/v1/auth/recovery/opaque/registration-init"), 0);
}

#[tokio::test]
async fn an_unchecked_account_head_holds_the_phrase() {
    let f = fixture(|seen, _| {
        (seen.path == "/v1/me/product-keys/app")
            .then(|| error("503 Service Unavailable", "unavailable"))
    })
    .await;
    assert_eq!(
        setup_start(&f.owner, &f.account).await.err(),
        Some(SetupError::Head(Blocked::Held))
    );
    assert_eq!(f.stub.hits("/v1/auth/recovery/opaque/registration-init"), 0);
}
