use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thelemail_api::ApiConfig;
use thelemail_core::account::settings::{Composing, ReplyDefault};
use thelemail_core::api::Call;
use thelemail_core::directory::codes::{DirectoryCode, TlogOutcome};
use thelemail_core::directory::{self, Outcome};
use thelemail_core::{Core, CoreEvent, account, keystore, realtime};
use thelemail_keystore::{
    AuthScheme, OpaqueCompleteLoginUnlockArgs, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse,
    OpaqueStartAuthArgs,
};
use thelemail_store::db::{generate_db_key, open_account_db};
use thelemail_store::directory::{Pins, seen};
use thelemail_store::tlog::{LogState, put_state, state as tlog_state};

fn core() -> Arc<Core> {
    let api =
        std::env::var("THELEMAIL_TEST_API").unwrap_or_else(|_| "http://localhost:8180".to_owned());
    let core = Core::new(ApiConfig {
        api_base: url::Url::parse(&api).expect("url"),
        submission_base: url::Url::parse("http://localhost:8181").expect("url"),
        web_origin: "http://localhost:5175".to_owned(),
        log_base: "http://127.0.0.1:9/".parse().unwrap(),
    })
    .expect("core");
    core.start();
    core
}

struct SignedIn {
    account_id: String,
    email: String,
    operation_id: String,
    grant: Value,
}

async fn sign_in(core: &Core) -> String {
    signed_in(core).await.account_id
}

async fn signed_in(core: &Core) -> SignedIn {
    let email = std::env::var("THELEMAIL_TEST_EMAIL").expect("THELEMAIL_TEST_EMAIL");
    let password = std::env::var("THELEMAIL_TEST_PASSWORD").expect("THELEMAIL_TEST_PASSWORD");
    let ks = core.keystore();
    let start = ks
        .opaque_start_auth(OpaqueStartAuthArgs {
            password,
            email: Some(email.clone()),
            recovery: false,
        })
        .await
        .expect("start auth");
    let operation_id = start.operation_id.clone();
    let init: Value = core
        .api()
        .public(
            Call::post("/v1/auth/login/init").json(&json!({ "email": email, "ke1": start.ke1 })),
        )
        .await
        .expect("login init");
    let account_id = init["accountId"].as_str().expect("accountId").to_owned();
    let ke3 = match ks
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: start.operation_id,
            account_id: account_id.clone(),
            ke2: init["ke2"].as_str().expect("ke2").to_owned(),
            recovery: false,
        })
        .await
    {
        OpaqueFinishAuthResponse::Ok { ke3, .. } => ke3,
        OpaqueFinishAuthResponse::Err { code, .. } => panic!("finish auth: {code}"),
    };
    let complete: Value = core
        .api()
        .public(Call::post("/v1/auth/login/complete").json(&json!({
            "challengeId": init["challengeId"],
            "ke3": ke3,
            "enrollPersistentSession": false
        })))
        .await
        .expect("login complete");
    let grant = complete.get("grant").cloned().unwrap_or(complete);
    core.auth().adopt(
        &account_id,
        grant["accessToken"].as_str().expect("accessToken"),
        Duration::from_secs(grant["expiresInSeconds"].as_u64().unwrap_or(60)),
        grant["csrfToken"].as_str(),
    );
    SignedIn {
        account_id,
        email,
        operation_id,
        grant,
    }
}

async fn until(
    events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    what: impl Fn(&CoreEvent) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if what(&events.recv().await.expect("events")) {
                return;
            }
        }
    })
    .await
    .expect("the event in time");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend and a dev account"]
async fn resources_refresh_and_hints_against_the_local_stack() {
    let desktop = core();
    let account_id = sign_in(&desktop).await;

    account::load_profile(&desktop, &account_id).await;
    account::load_settings(&desktop, &account_id).await;
    account::load_billing(&desktop, &account_id).await;
    let profile = desktop.account().profile(&account_id);
    assert_eq!(
        profile.data().map(|m| m.account_id.as_str()),
        Some(account_id.as_str()),
        "{profile:?}"
    );
    let settings = desktop.account().settings(&account_id);
    assert!(settings.is_loaded(), "{settings:?}");
    let billing = desktop.account().billing(&account_id);
    assert!(billing.is_loaded(), "{billing:?}");
    assert!(desktop.account().catalog().is_loaded());

    desktop
        .auth()
        .adopt(&account_id, "not-a-token", Duration::from_secs(900), None);
    let mut events = desktop.subscribe();
    account::load_profile(&desktop, &account_id).await;
    let reloaded = desktop.account().profile(&account_id);
    assert!(
        reloaded.error().is_none(),
        "a rejected token must refresh through the saved cookie: {reloaded:?}"
    );
    assert!(!desktop.auth().is_lost(&account_id));
    until(&mut events, |e| {
        matches!(e, CoreEvent::ProfileChanged { .. })
    })
    .await;

    realtime::open(&desktop, &account_id).unwrap();
    until(&mut events, |e| {
        matches!(e, CoreEvent::RealtimeState { open: true, .. })
    })
    .await;

    let web = core();
    assert_eq!(sign_in(&web).await, account_id);
    account::load_settings(&web, &account_id).await;
    let before = web
        .account()
        .settings(&account_id)
        .data()
        .map(|s| s.composing)
        .expect("settings on the second device");
    let flipped = Composing {
        reply_default: match before.reply_default {
            ReplyDefault::Reply => ReplyDefault::All,
            ReplyDefault::All => ReplyDefault::Reply,
        },
        ..before
    };
    account::persist_composing(&web, &account_id, flipped)
        .await
        .expect("write from the second device");
    until(&mut events, |e| {
        matches!(e, CoreEvent::Hint(h) if h.kind.is(realtime::Entity::Settings, realtime::Action::Updated))
    })
    .await;
    until(&mut events, |e| {
        matches!(e, CoreEvent::SettingsChanged { .. })
    })
    .await;
    let seen = desktop
        .account()
        .settings(&account_id)
        .data()
        .map(|s| s.composing.reply_default);
    assert_eq!(seen, Some(flipped.reply_default));

    account::persist_composing(&web, &account_id, before)
        .await
        .expect("restore the setting");
    desktop.realtime().close(&account_id);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend, two dev accounts and a devroot build with the local directory key"]
async fn the_directory_verifies_and_pins_against_the_local_stack() {
    let peer = std::env::var("THELEMAIL_TEST_PEER").expect("THELEMAIL_TEST_PEER");
    let desktop = core();
    let me = signed_in(&desktop).await;
    let g = &me.grant;
    let unlocked = keystore::opaque_complete_login_unlock(
        &desktop,
        OpaqueCompleteLoginUnlockArgs {
            operation_id: me.operation_id.clone(),
            account_id: me.account_id.clone(),
            encrypted_private_key: g["encryptedPrivateKey"].as_str().unwrap().to_owned(),
            wrapped_master_key: g["wrappedMasterKey"].as_str().unwrap().to_owned(),
            master_key_id: g["masterKeyId"].as_str().unwrap().to_owned(),
            opaque_params_version: g["opaqueParamsVersion"].as_i64().unwrap_or(1),
            server_auth_scheme: AuthScheme::OpaqueV1,
        },
    )
    .await
    .expect("unlock");
    assert!(
        serde_json::to_value(&unlocked).unwrap()["ok"] == json!(true),
        "{unlocked:?}"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("offline.db");
    let key = generate_db_key();
    let conn = open_account_db(&path, &key, &me.account_id).expect("mirror");
    desktop
        .mirror()
        .adopt_connection(&me.account_id, conn)
        .unwrap();

    let to = match directory::recipient(&desktop, &me.account_id, &peer, None).await {
        Outcome::Verified(to) => to,
        other => panic!("recipient did not verify: {other:?}"),
    };
    assert!(to.verification.first_contact);
    let TlogOutcome::Verified {
        origin,
        tree_size: logged_at,
        ..
    } = to.verification.tlog.clone()
    else {
        panic!(
            "recipient was not checked against the log: {:?}",
            to.verification.tlog
        )
    };
    assert_eq!(
        Some(origin.as_str()),
        desktop.log().policy().map(|p| p.origin.as_str())
    );
    let Outcome::Verified(from) = directory::sender(&desktop, &me.account_id, &peer, None).await
    else {
        panic!("sender did not verify")
    };
    assert!(!from.verification.first_contact);
    assert_eq!(
        from.verification.statement.key_fingerprint,
        to.verification.statement.key_fingerprint
    );

    let profile: Value = desktop
        .api()
        .json(&me.account_id, Call::get("/v1/me"))
        .await
        .expect("me");
    let fingerprint = profile["keyFingerprint"].as_str().unwrap().to_lowercase();
    let own = directory::own(&desktop, &me.account_id, &me.email, &fingerprint, None).await;
    assert!(
        matches!(
            &own,
            Outcome::Verified(directory::verify::OwnStatement::Verified { .. })
        ),
        "{own:?}"
    );

    desktop.mirror().take_connection(&me.account_id);
    let reopened = open_account_db(&path, &key, &me.account_id).expect("reopen");
    let pinned = seen(&reopened, Pins::Contacts, &peer.to_lowercase())
        .unwrap()
        .expect("pin survives a reopen");
    assert_eq!(
        pinned.key_fingerprint,
        to.verification.statement.key_fingerprint
    );
    assert!(
        seen(&reopened, Pins::Own, &me.email.to_lowercase())
            .unwrap()
            .is_some()
    );

    let accepted = tlog_state(&reopened, &origin)
        .unwrap()
        .expect("the accepted tree survives a reopen");
    assert!(accepted.tree_size >= logged_at);
    let forged = LogState {
        root_hash: vec![0x42; 32],
        ..accepted.clone()
    };
    put_state(&reopened, &forged).unwrap();
    desktop
        .mirror()
        .adopt_connection(&me.account_id, reopened)
        .unwrap();
    let Outcome::Refused(refusal) =
        directory::recipient(&desktop, &me.account_id, &peer, None).await
    else {
        panic!("a forked log was not refused")
    };
    assert!(
        matches!(
            refusal.code,
            DirectoryCode::TlogCheckpointConflict | DirectoryCode::TlogConsistencyInvalid
        ),
        "{refusal:?}"
    );
    let kept = desktop
        .mirror()
        .with_conn(&me.account_id, |c| {
            tlog_state(c, &origin).map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(kept, Some(forged));
}
