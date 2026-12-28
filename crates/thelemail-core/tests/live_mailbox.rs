use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use thelemail_api::ApiConfig;
use thelemail_core::api::Call;
use thelemail_core::mailbox::{self, MailFolder, SystemFolder, Verb, ViewQuery};
use thelemail_core::{Core, keystore, productkeys};
use thelemail_keystore::{
    AuthScheme, OpaqueCompleteLoginUnlockArgs, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse,
    OpaqueStartAuthArgs,
};
use thelemail_store::db::{generate_db_key, open_account_db};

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

async fn unlocked(core: &Arc<Core>) -> String {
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
            operation_id: start.operation_id.clone(),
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
    let g = complete.get("grant").cloned().unwrap_or(complete);
    core.auth().adopt(
        &account_id,
        g["accessToken"].as_str().expect("accessToken"),
        Duration::from_secs(g["expiresInSeconds"].as_u64().unwrap_or(60)),
        g["csrfToken"].as_str(),
    );
    keystore::opaque_complete_login_unlock(
        core,
        OpaqueCompleteLoginUnlockArgs {
            operation_id: start.operation_id,
            account_id: account_id.clone(),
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
        productkeys::verify_or_clear(core, &account_id).await,
        "product keys must verify"
    );
    account_id
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires a local backend and a dev account with mail"]
async fn every_list_view_loads_and_actions_round_trip_against_the_local_stack() {
    let desktop = core();
    let account_id = unlocked(&desktop).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let conn = open_account_db(
        &dir.path().join("offline.db"),
        &generate_db_key(),
        &account_id,
    )
    .expect("mirror");
    desktop
        .mirror()
        .adopt_connection(&account_id, conn)
        .expect("adopt");

    for folder in [
        SystemFolder::Inbox,
        SystemFolder::Sent,
        SystemFolder::Archive,
        SystemFolder::Starred,
        SystemFolder::Snoozed,
        SystemFolder::Spam,
        SystemFolder::Trash,
    ] {
        let query = ViewQuery::of(MailFolder::System(folder));
        mailbox::ensure_loaded(&desktop, &account_id, &query).await;
        let snap = desktop.mailbox().snapshot(&account_id, &query);
        assert!(snap.loaded, "{folder:?}: {snap:?}");
        assert!(snap.load_error.is_none(), "{folder:?}: {snap:?}");
        assert!(!snap.offline, "{folder:?}");
        assert!(
            snap.rows.iter().all(|r| !r.is_locked()),
            "{folder:?} has rows read while the keys were locked"
        );
    }

    let inbox = ViewQuery::of(MailFolder::INBOX);
    let first = desktop
        .mailbox()
        .snapshot(&account_id, &inbox)
        .rows
        .iter()
        .find(|r| r.thread_count.is_none())
        .cloned()
        .expect("a single-message inbox row");

    let star = if first.starred {
        Verb::Unstar
    } else {
        Verb::Star
    };
    mailbox::act(&desktop, &account_id, &first.id, star)
        .await
        .expect("star");
    let flipped = desktop
        .mailbox()
        .find_any(&account_id, &first.id)
        .expect("row");
    assert_ne!(flipped.starred, first.starred);
    let back = if first.starred {
        Verb::Star
    } else {
        Verb::Unstar
    };
    mailbox::act(&desktop, &account_id, &first.id, back)
        .await
        .expect("unstar");

    let undo = mailbox::act(&desktop, &account_id, &first.id, Verb::Archive)
        .await
        .expect("archive")
        .expect("an undo");
    assert!(
        !desktop
            .mailbox()
            .snapshot(&account_id, &inbox)
            .rows
            .iter()
            .any(|r| r.id == first.id)
    );
    mailbox::undo(&desktop, &account_id, undo)
        .await
        .expect("undo");
    mailbox::refresh(&desktop, &account_id, std::slice::from_ref(&inbox)).await;
    let row = desktop
        .mailbox()
        .find(&account_id, &first.id)
        .expect("back in the inbox");
    assert!(row.folder.is(SystemFolder::Inbox));
    assert_eq!(row.starred, first.starred);

    let thread = mailbox::thread::hydrate(&desktop, &account_id, &first.id)
        .await
        .expect("thread")
        .expect("entries");
    assert!(thread.entries.iter().any(|e| e.row.id == first.id));
}
