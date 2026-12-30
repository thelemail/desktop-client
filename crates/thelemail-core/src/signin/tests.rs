use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use thelemail_keystore::{
    OpaqueFinalizeRegisterArgs, OpaqueFinishRegistrationArgs, OpaqueStartRegistrationArgs,
};

use super::*;
use crate::migration_server::{Behaviour, GOOD_CODE, MigrationServer, adopt_store};
use crate::opaque_server::Server;
use crate::stub::{ACCOUNT, Seen, Stub, error, json as reply};

const EMAIL: &str = "nora@thelemail.test";
pub(crate) const PASSWORD: &str = "a long and sturdy passphrase";
const OTHER: &str = "9d9d9d9d-9d9d-4d9d-8d9d-9d9d9d9d9d9d";

struct Registered {
    record: String,
    wrapped_master_key: String,
    master_key_id: String,
    encrypted_private_key: String,
}

async fn register(core: &Core, server: &Server) -> Registered {
    let ks = core.keystore();
    let start = ks
        .opaque_start_registration(OpaqueStartRegistrationArgs {
            email: EMAIL.to_owned(),
            password: PASSWORD.to_owned(),
        })
        .await
        .expect("registration start");
    let response = server.ask(json!({
        "op": "register", "accountId": ACCOUNT,
        "message": start.registration_request, "recovery": false
    }));
    let finished = serde_json::to_value(
        ks.opaque_finish_registration(
            OpaqueFinishRegistrationArgs {
                operation_id: start.operation_id.clone(),
                account_id: ACCOUNT.to_owned(),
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
        account_id: ACCOUNT.to_owned(),
    });
    ks.clear(ACCOUNT);
    let s = |k: &str| finished[k].as_str().unwrap().to_owned();
    Registered {
        record: s("opaqueRecord"),
        wrapped_master_key: s("wrappedMasterKey"),
        master_key_id: s("masterKeyId"),
        encrypted_private_key: s("encryptedPrivateKey"),
    }
}

fn grant(account: &Registered) -> String {
    json!({
        "accessToken": "access", "tokenType": "Bearer", "expiresInSeconds": 900,
        "accountId": ACCOUNT, "csrfToken": "csrf",
        "encryptedPrivateKey": account.encrypted_private_key,
        "wrappedMasterKey": account.wrapped_master_key,
        "masterKeyId": account.master_key_id,
        "opaqueParamsVersion": 1
    })
    .to_string()
}

fn me() -> String {
    json!({
        "accountId": ACCOUNT, "email": EMAIL, "fullName": "Nora", "status": "active",
        "createdAt": "t", "keyFingerprint": "ab", "keyVersion": 1
    })
    .to_string()
}

pub(crate) fn body(seen: &Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap_or(Value::Null)
}

pub(crate) struct Fixture {
    pub(crate) core: Arc<Core>,
    pub(crate) stub: Stub,
    _server: Arc<Server>,
}

type Extra = dyn Fn(&Seen, usize, &str) -> Option<String> + Send + Sync;

async fn fixture_with(
    challenge: Option<Value>,
    extra: impl Fn(&Seen, usize, &str) -> Option<String> + Send + Sync + 'static,
) -> Fixture {
    let server = Arc::new(Server::start());
    let probe = Stub::start(|_, _| reply("200 OK", "{}")).await;
    let scratch = Core::with_net(thelemail_api::Net::new(probe.config()).expect("net"));
    let account = register(&scratch, &server).await;
    let record = account.record.clone();
    let granted = grant(&account);
    let answering = server.clone();
    let extra: Arc<Extra> = Arc::new(extra);
    let stub = Stub::start(move |seen, hit| {
        if let Some(answer) = extra(seen, hit, &granted) {
            return answer;
        }
        match seen.path.as_str() {
            "/v1/auth/login/init" => {
                let ke2 = answering.ask(json!({
                    "op": "login", "accountId": ACCOUNT, "message": body(seen)["ke1"],
                    "record": record, "recovery": false
                }));
                let mut init = json!({"challengeId": "c1", "challengeTtlSeconds": 60, "accountId": ACCOUNT, "ke2": ke2});
                if let Some(challenge) = &challenge {
                    init["proofChallenge"] = challenge.clone();
                }
                reply("200 OK", &init.to_string())
            }
            "/v1/auth/login/complete" => reply("200 OK", &granted),
            "/v1/me" => reply("200 OK", &me()),
            "/v1/auth/step-up/opaque/init" | "/v1/me/deletion/opaque/init" => {
                let ke2 = answering.ask(json!({
                    "op": "login", "accountId": ACCOUNT, "message": body(seen)["ke1"],
                    "record": record, "recovery": false
                }));
                reply(
                    "200 OK",
                    &json!({"challengeId": "s1", "challengeTtlSeconds": 60, "ke2": ke2}).to_string(),
                )
            }
            "/v1/auth/step-up/opaque/confirm" => crate::stub::refreshed("stepped"),
            "/v1/me/deletion/opaque/confirm" => reply(
                "200 OK",
                r#"{"requestedAt":"2026-12-05T10:00:00Z","purgeAt":"2027-01-04T10:00:00Z"}"#,
            ),
            _ => error("404 Not Found", "not_found"),
        }
    })
    .await;
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    Fixture {
        core,
        stub,
        _server: server,
    }
}

pub(crate) async fn fixture(
    extra: impl Fn(&Seen, usize, &str) -> Option<String> + Send + Sync + 'static,
) -> Fixture {
    fixture_with(None, extra).await
}

fn credentials(password: &str) -> Credentials {
    Credentials {
        email: EMAIL.to_owned(),
        password: Zeroizing::new(password.to_owned()),
        remember: false,
    }
}

fn idle() -> watch::Receiver<bool> {
    watch::channel(false).1
}

async fn run(
    core: &Arc<Core>,
    password: &str,
    expect: Option<&str>,
) -> Result<Outcome, SignInError> {
    sign_in(core, &credentials(password), expect, idle(), &|_| {}).await
}

fn unlocked(core: &Core) -> bool {
    crate::keystore::status(core)
        .accounts
        .iter()
        .any(|a| a.account_id == ACCOUNT && a.unlocked)
}

pub(crate) fn last(stub: &Stub, path: &str) -> Seen {
    stub.requests()
        .into_iter()
        .rev()
        .find(|s| s.path == path)
        .unwrap_or_else(|| panic!("no request to {path}"))
}

#[tokio::test]
async fn a_password_signs_in_and_opens_the_vault() {
    let f = fixture(|_, _, _| None).await;
    let Ok(Outcome::SignedIn(signed)) = run(&f.core, PASSWORD, None).await else {
        panic!("expected a signed-in outcome");
    };
    assert_eq!(signed.account_id, ACCOUNT);
    assert_eq!(signed.email, EMAIL);
    assert!(unlocked(&f.core));
    assert!(f.core.auth().has_token(ACCOUNT));
    assert_eq!(f.core.accounts().active().as_deref(), Some(ACCOUNT));
    assert_eq!(
        f.core.accounts().by_id(ACCOUNT).map(|r| r.slot),
        Some(signed.slot)
    );
    let complete = last(&f.stub, "/v1/auth/login/complete");
    assert_eq!(body(&complete)["enrollPersistentSession"], false);
    assert_eq!(body(&complete)["credentialMigrations"], true);
    assert_eq!(
        body(&last(&f.stub, "/v1/auth/login/init"))["credentialMigrations"],
        true
    );
    assert!(body(&complete).get("proof").is_none());
    assert_eq!(complete.header("X-Client"), Some("desktop"));
}

#[tokio::test]
async fn a_bound_grant_ties_later_calls_to_the_key_that_signed_in() {
    let f = fixture(|seen, _, granted| {
        (seen.path == "/v1/auth/login/complete")
            .then(|| reply("200 OK", &granted.replace("\"Bearer\"", "\"DPoP\"")))
    })
    .await;
    assert!(matches!(
        run(&f.core, PASSWORD, None).await,
        Ok(Outcome::SignedIn(_))
    ));
    let complete = last(&f.stub, "/v1/auth/login/complete");
    let (bound, claims) = complete.proof().expect("login proof");
    assert_eq!(claims["htm"], "POST");
    assert!(claims.get("ath").is_none());
    assert!(complete.header("authorization").is_none());
    let me = last(&f.stub, "/v1/me");
    assert_eq!(me.header("authorization"), Some("DPoP access"));
    let (header, claims) = me.proof().expect("resource proof");
    assert_eq!(header["jwk"], bound["jwk"]);
    assert_eq!(
        claims["ath"],
        crate::dpop::proof::access_token_hash("access")
    );
}

#[tokio::test]
async fn a_refused_login_leaves_no_proof_key() {
    let f = fixture(|seen, _, _| {
        (seen.path == "/v1/auth/login/complete")
            .then(|| error("401 Unauthorized", "invalid_credentials"))
    })
    .await;
    assert_eq!(
        run(&f.core, PASSWORD, None).await.err(),
        Some(SignInError::WrongCredentials)
    );
    assert!(last(&f.stub, "/v1/auth/login/complete").proof().is_some());
    assert!(!f.core.auth().dpop().holds(ACCOUNT));
}

#[tokio::test]
async fn the_decoy_account_of_an_unknown_email_leaves_no_proof_key() {
    let f = fixture(|seen, _, _| match seen.path.as_str() {
        "/v1/auth/login/init" => Some(reply(
            "200 OK",
            &json!({"challengeId": "c1", "accountId": OTHER, "ke2": "AAAA"}).to_string(),
        )),
        "/v1/auth/login/complete" => Some(error("401 Unauthorized", "invalid_credentials")),
        _ => None,
    })
    .await;
    assert!(run(&f.core, PASSWORD, None).await.is_err());
    assert_eq!(f.stub.hits("/v1/auth/login/complete"), 0);
    assert!(!f.core.auth().dpop().holds(OTHER));
}

#[tokio::test]
async fn a_failed_login_keeps_the_key_of_a_signed_in_account() {
    let f = fixture(|seen, _, _| {
        (seen.path == "/v1/auth/login/complete")
            .then(|| error("401 Unauthorized", "invalid_credentials"))
    })
    .await;
    f.core.accounts().add(ACCOUNT, EMAIL);
    let held = f
        .core
        .auth()
        .dpop()
        .proof(
            Some(ACCOUNT),
            "GET",
            "https://api.thelemail.test/v1/me",
            None,
            0,
        )
        .expect("proof key");
    assert!(run(&f.core, PASSWORD, None).await.is_err());
    assert!(f.core.auth().dpop().holds(ACCOUNT));
    let (header, _) = last(&f.stub, "/v1/auth/login/complete")
        .proof()
        .expect("login proof");
    let held: Value = serde_json::from_slice(
        &base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            held.split('.').next().expect("header"),
        )
        .expect("base64"),
    )
    .expect("json");
    assert_eq!(header["jwk"], held["jwk"]);
}

#[tokio::test]
async fn an_abandoned_second_factor_leaves_no_proof_key() {
    let f = fixture(|seen, _, _| two_factor(seen)).await;
    let pending = pending(&f).await;
    assert!(f.core.auth().dpop().holds(ACCOUNT));
    drop(pending);
    assert!(!f.core.auth().dpop().holds(ACCOUNT));
}

#[tokio::test]
async fn a_successful_login_keeps_its_proof_key() {
    let f = fixture(|_, _, _| None).await;
    assert!(matches!(
        run(&f.core, PASSWORD, None).await,
        Ok(Outcome::SignedIn(_))
    ));
    assert!(f.core.auth().dpop().holds(ACCOUNT));
}

#[tokio::test]
async fn a_wrong_password_never_reaches_completion() {
    let f = fixture(|_, _, _| None).await;
    let err = run(&f.core, "not the passphrase", None).await.err();
    assert_eq!(err, Some(SignInError::WrongCredentials));
    assert_eq!(f.stub.hits("/v1/auth/login/complete"), 0);
    assert!(!f.core.auth().has_token(ACCOUNT));
    assert!(f.core.accounts().by_id(ACCOUNT).is_none());
}

#[tokio::test]
async fn an_srp_account_is_sent_to_the_web() {
    let f = fixture(|seen, _, _| {
        (seen.path == "/v1/auth/login/init").then(|| {
            reply(
                "200 OK",
                r#"{"challengeId":"c","challengeTtlSeconds":60,"salt":"s","modulus":"m","serverPublicEphemeral":"b"}"#,
            )
        })
    })
    .await;
    assert_eq!(
        run(&f.core, PASSWORD, None).await.err(),
        Some(SignInError::Legacy)
    );
    assert_eq!(f.stub.hits("/v1/auth/login/complete"), 0);
}

#[tokio::test]
async fn unlocking_a_slot_refuses_another_account() {
    let f = fixture(|_, _, _| None).await;
    let err = run(&f.core, PASSWORD, Some(OTHER)).await.err();
    assert_eq!(err, Some(SignInError::AccountMismatch));
    assert_eq!(f.stub.hits("/v1/auth/login/complete"), 0);
}

#[tokio::test]
async fn server_refusals_map_to_their_messages() {
    for (status, code, expected) in [
        (
            "403 Forbidden",
            "auth_origin_unavailable",
            SignInError::OriginUnavailable,
        ),
        (
            "429 Too Many Requests",
            "rate_limited",
            SignInError::RateLimited,
        ),
        ("503 Service Unavailable", "server_busy", SignInError::Busy),
        (
            "422 Unprocessable Entity",
            "proof_invalid",
            SignInError::ProofFailed,
        ),
        (
            "500 Internal Server Error",
            "internal_error",
            SignInError::Http(500),
        ),
    ] {
        let f = fixture(move |seen, _, _| {
            (seen.path == "/v1/auth/login/complete").then(|| error(status, code))
        })
        .await;
        assert_eq!(
            run(&f.core, PASSWORD, None).await.err(),
            Some(expected),
            "{code}"
        );
        assert!(!f.core.auth().has_token(ACCOUNT));
    }
}

#[tokio::test]
async fn a_restartable_proof_error_retries_the_whole_login_once() {
    let f = fixture(|seen, hit, _| {
        (seen.path == "/v1/auth/login/complete" && hit == 1)
            .then(|| error("422 Unprocessable Entity", "proof_required"))
    })
    .await;
    assert!(matches!(
        run(&f.core, PASSWORD, None).await,
        Ok(Outcome::SignedIn(_))
    ));
    assert_eq!(f.stub.hits("/v1/auth/login/init"), 2);
}

#[tokio::test]
async fn a_proof_challenge_is_solved_and_sent() {
    let challenge = json!({
        "parameters": {
            "algorithm": "PBKDF2/SHA-256", "nonce": "515273eca48095b0c64945aa",
            "salt": "7eb2b73ed6f1b0fedc2049e0", "cost": 100, "keyLength": 32,
            "keyPrefix": "00", "expiresAt": 4102444800u64, "data": {"p": "login"}
        },
        "signature": "b54f4015c02f1b10db2224685389853fc691a066a6b26f8f596ea1b1eccff8fe"
    });
    let f = fixture_with(Some(challenge), |_, _, _| None).await;
    let flips = Arc::new(AtomicUsize::new(0));
    let counted = flips.clone();
    let outcome = sign_in(&f.core, &credentials(PASSWORD), None, idle(), &move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
    })
    .await;
    assert!(
        matches!(outcome, Ok(Outcome::SignedIn(_))),
        "{:?}",
        outcome.err()
    );
    assert_eq!(flips.load(Ordering::SeqCst), 2);
    let complete = last(&f.stub, "/v1/auth/login/complete");
    assert!(
        body(&complete)["proof"]
            .as_str()
            .is_some_and(|p| !p.is_empty())
    );
}

#[tokio::test]
async fn a_grant_that_does_not_open_the_vault_leaves_no_session() {
    let f = fixture(|seen, _, granted| {
        (seen.path == "/v1/auth/login/complete").then(|| {
            let mut grant: Value = serde_json::from_str(granted).unwrap();
            grant["masterKeyId"] = json!("another-key");
            reply("200 OK", &grant.to_string())
        })
    })
    .await;
    assert_eq!(
        run(&f.core, PASSWORD, None).await.err(),
        Some(SignInError::UnlockFailed)
    );
    assert!(!f.core.auth().has_token(ACCOUNT));
    assert!(!unlocked(&f.core));
}

#[tokio::test]
async fn a_cancelled_sign_in_stops_before_the_server() {
    let f = fixture(|_, _, _| None).await;
    let (stop, cancel) = watch::channel(true);
    let outcome = sign_in(&f.core, &credentials(PASSWORD), None, cancel, &|_| {}).await;
    drop(stop);
    assert_eq!(outcome.err(), Some(SignInError::Cancelled));
    assert!(f.stub.requests().is_empty());
}

fn two_factor(seen: &Seen) -> Option<String> {
    (seen.path == "/v1/auth/login/complete").then(|| {
        reply(
            "200 OK",
            r#"{"accountId":"0c0c0c0c-0c0c-4c0c-8c0c-0c0c0c0c0c0c","twoFactor":{"pendingToken":"pt","expiresInSeconds":300,"methods":["totp","backupCode"]}}"#,
        )
    })
}

fn entered(outcome: Result<Outcome, SignInError>) -> SignedIn {
    match outcome {
        Ok(Outcome::SignedIn(signed)) => signed,
        Ok(Outcome::TwoFactor(_)) => panic!("expected a signed-in outcome, got a challenge"),
        Err(err) => panic!("expected a signed-in outcome, got {err:?}"),
    }
}

async fn pending(f: &Fixture) -> Pending {
    match run(&f.core, PASSWORD, None).await {
        Ok(Outcome::TwoFactor(pending)) => pending,
        Ok(Outcome::SignedIn(_)) => panic!("expected a two-factor challenge"),
        Err(err) => panic!("expected a two-factor challenge, got {err:?}"),
    }
}

#[tokio::test]
async fn an_authenticator_code_finishes_after_a_rejection() {
    let f = fixture(|seen, hit, granted| {
        two_factor(seen).or_else(|| {
            (seen.path == "/v1/auth/2fa/totp/verify").then(|| {
                if hit == 1 {
                    error("401 Unauthorized", "invalid_credentials")
                } else {
                    reply("200 OK", granted)
                }
            })
        })
    })
    .await;
    let mut pending = pending(&f).await;
    assert_eq!(
        pending.methods(),
        &[TwoFactorMethod::Totp, TwoFactorMethod::BackupCode]
    );
    assert!(!f.core.auth().has_token(ACCOUNT));
    assert_eq!(
        verify_two_factor(&mut pending, CodeKind::Totp, "000000")
            .await
            .err(),
        Some(SignInError::CodeRejected)
    );
    let signed = entered(verify_two_factor(&mut pending, CodeKind::Totp, "123456").await);
    assert_eq!(signed.account_id, ACCOUNT);
    assert!(unlocked(&f.core));
    assert_eq!(
        body(&last(&f.stub, "/v1/auth/2fa/totp/verify")),
        json!({"pendingToken": "pt", "code": "123456", "enrollPersistentSession": false})
    );
    let (login, _) = last(&f.stub, "/v1/auth/login/complete")
        .proof()
        .expect("login proof");
    let (verify, _) = last(&f.stub, "/v1/auth/2fa/totp/verify")
        .proof()
        .expect("verify proof");
    assert_eq!(login["jwk"], verify["jwk"]);
}

#[tokio::test]
async fn a_backup_code_finishes_the_sign_in() {
    let f = fixture(|seen, _, granted| {
        two_factor(seen).or_else(|| {
            (seen.path == "/v1/auth/2fa/backup-code/verify").then(|| reply("200 OK", granted))
        })
    })
    .await;
    let mut pending = pending(&f).await;
    let signed = entered(verify_two_factor(&mut pending, CodeKind::Backup, "ABCD-EFGH-IJKL").await);
    assert_eq!(signed.account_id, ACCOUNT);
    assert!(unlocked(&f.core));
    assert_eq!(f.stub.hits("/v1/auth/2fa/totp/verify"), 0);
}

#[tokio::test]
async fn an_expired_challenge_is_spent() {
    let f = fixture(|seen, _, _| {
        two_factor(seen).or_else(|| {
            (seen.path == "/v1/auth/2fa/totp/verify").then(|| error("410 Gone", "not_found"))
        })
    })
    .await;
    let mut pending = pending(&f).await;
    assert_eq!(
        verify_two_factor(&mut pending, CodeKind::Totp, "123456")
            .await
            .err(),
        Some(SignInError::ChallengeExpired)
    );
    assert_eq!(
        verify_two_factor(&mut pending, CodeKind::Totp, "123456")
            .await
            .err(),
        Some(SignInError::ChallengeExpired)
    );
    assert_eq!(f.stub.hits("/v1/auth/2fa/totp/verify"), 1);
    assert!(!unlocked(&f.core));
}

#[tokio::test]
async fn a_dropped_challenge_releases_the_keystore_operation() {
    let f = fixture(|seen, _, granted| {
        two_factor(seen)
            .or_else(|| (seen.path == "/v1/auth/2fa/totp/verify").then(|| reply("200 OK", granted)))
    })
    .await;
    let mut first = pending(&f).await;
    first.spend();
    assert_eq!(
        verify_two_factor(&mut first, CodeKind::Totp, "123456")
            .await
            .err(),
        Some(SignInError::ChallengeExpired)
    );
    assert!(!unlocked(&f.core));
}

pub(crate) async fn signed_in(f: &Fixture) {
    assert!(matches!(
        run(&f.core, PASSWORD, None).await,
        Ok(Outcome::SignedIn(_))
    ));
}

fn csrf_of(core: &Core) -> Option<String> {
    core.auth().csrf(ACCOUNT).map(|c| c.as_str().to_owned())
}

#[tokio::test]
async fn a_step_up_rotates_the_session() {
    let f = fixture(|_, _, _| None).await;
    signed_in(&f).await;
    let password = Zeroizing::new(PASSWORD.to_owned());
    let proof = crate::api::twofactor::Proof::totp("123456");
    assert_eq!(
        step_up(&f.core, ACCOUNT, &password, Some(proof)).await,
        Ok(())
    );
    assert_eq!(csrf_of(&f.core).as_deref(), Some("csrf-stepped"));
    let confirm = last(&f.stub, "/v1/auth/step-up/opaque/confirm");
    assert_eq!(body(&confirm)["challengeId"], "s1");
    assert_eq!(
        body(&confirm)["proof"],
        json!({"method": "totp", "code": "123456"})
    );
    assert_eq!(confirm.header("Authorization"), Some("Bearer access"));
    let (_, claims) = confirm.proof().expect("step-up proof");
    assert_eq!(
        claims["ath"],
        crate::dpop::proof::access_token_hash("access")
    );
}

#[tokio::test]
async fn a_wrong_step_up_password_never_confirms() {
    let f = fixture(|_, _, _| None).await;
    signed_in(&f).await;
    let password = Zeroizing::new("not it".to_owned());
    assert_eq!(
        step_up(&f.core, ACCOUNT, &password, None).await,
        Err(StepUpError::Password)
    );
    assert_eq!(f.stub.hits("/v1/auth/step-up/opaque/confirm"), 0);
    assert_eq!(csrf_of(&f.core).as_deref(), Some("csrf"));
}

#[tokio::test]
async fn step_up_refusals_map_to_their_messages() {
    for (status, with_code, expected) in [
        ("401 Unauthorized", true, StepUpError::NotVerified),
        ("401 Unauthorized", false, StepUpError::Password),
        ("409 Conflict", false, StepUpError::Upgrade),
        ("429 Too Many Requests", false, StepUpError::Locked),
        ("502 Bad Gateway", false, StepUpError::Network),
    ] {
        let f = fixture(move |seen, _, _| {
            (seen.path == "/v1/auth/step-up/opaque/confirm").then(|| error(status, "refused"))
        })
        .await;
        signed_in(&f).await;
        let password = Zeroizing::new(PASSWORD.to_owned());
        let proof = with_code.then(|| crate::api::twofactor::Proof::backup("AAAA-BBBB"));
        assert_eq!(
            step_up(&f.core, ACCOUNT, &password, proof).await,
            Err(expected),
            "{status}"
        );
    }
}

#[tokio::test]
async fn a_step_up_needs_an_opaque_account() {
    let f = fixture(|_, _, _| None).await;
    let password = Zeroizing::new(PASSWORD.to_owned());
    assert_eq!(
        step_up(&f.core, ACCOUNT, &password, None).await,
        Err(StepUpError::Upgrade)
    );
    assert!(f.stub.requests().is_empty());
}

async fn offered(behaviour: Behaviour) -> (Fixture, Arc<MigrationServer>) {
    let server = MigrationServer::without_head(ACCOUNT, behaviour);
    let answering = server.clone();
    let f = fixture(move |seen, _, granted| {
        if seen.path == "/v1/auth/login/complete" {
            let mut grant: Value = serde_json::from_str(granted).unwrap();
            grant["credentialMigration"] =
                json!({"kind": "opaque_reregister", "grant": "login-grant", "ttlSeconds": 600});
            return Some(reply("200 OK", &grant.to_string()));
        }
        answering.answer(seen)
    })
    .await;
    adopt_store(&f.core, ACCOUNT);
    (f, server)
}

fn asked(f: &Fixture, end: &str) -> bool {
    f.stub.requests().iter().any(|s| s.path.ends_with(end))
}

#[tokio::test]
async fn an_offered_upgrade_finishes_before_the_sign_in() {
    let (f, server) = offered(Behaviour::default()).await;
    entered(run(&f.core, PASSWORD, None).await);
    assert_eq!(server.migration_state(), "active");
    let start = last(&f.stub, "/v1/auth/migrations/from-login");
    assert_eq!(body(&start)["grantToken"], "login-grant");
    assert!(start.header("Origin").is_none());
    assert!(unlocked(&f.core));
}

#[tokio::test]
async fn a_failed_upgrade_never_blocks_the_sign_in() {
    for behaviour in [
        Behaviour {
            corrupt: Some("wrappedMasterKey"),
            ..Behaviour::default()
        },
        Behaviour {
            refuse: Some(("/from-login", "503 Service Unavailable", "server_busy")),
            ..Behaviour::default()
        },
    ] {
        let (f, _server) = offered(behaviour).await;
        entered(run(&f.core, PASSWORD, None).await);
        assert!(unlocked(&f.core));
        assert!(!asked(&f, "/activate"));
    }
}

#[tokio::test]
async fn an_upgrade_that_asks_for_a_code_can_be_finished_or_skipped() {
    let two_factor = || Behaviour {
        two_factor: true,
        ..Behaviour::default()
    };
    let (f, server) = offered(two_factor()).await;
    let mut waiting = pending(&f).await;
    assert!(waiting.is_upgrade());
    assert!(f.core.accounts().by_id(ACCOUNT).is_none());
    assert_eq!(
        verify_two_factor(&mut waiting, CodeKind::Totp, "000000")
            .await
            .err(),
        Some(SignInError::CodeRejected)
    );
    entered(verify_two_factor(&mut waiting, CodeKind::Totp, GOOD_CODE).await);
    assert_eq!(server.migration_state(), "active");

    let (f, server) = offered(two_factor()).await;
    let waiting = pending(&f).await;
    skip_upgrade(waiting).await.expect("signed in");
    assert_eq!(server.migration_state(), "abandoned");
    assert!(unlocked(&f.core));
    assert!(f.core.accounts().by_id(ACCOUNT).is_some());
}

#[tokio::test]
async fn a_dropped_upgrade_leaves_no_session() {
    let (f, _server) = offered(Behaviour {
        two_factor: true,
        ..Behaviour::default()
    })
    .await;
    drop(pending(&f).await);
    assert!(!unlocked(&f.core));
    assert!(!f.core.auth().has_token(ACCOUNT));
    assert!(!f.core.auth().dpop().holds(ACCOUNT));
}
