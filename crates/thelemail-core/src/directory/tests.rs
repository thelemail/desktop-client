use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_api::Net;
use thelemail_keystore::{SavedKeys, WrappedSecret};
use thelemail_store::directory::{Pins, seen};
use thelemail_trust::Family;

use super::roots::{Root, TEST_ROOT};
use super::{Outcome, Unreachable, recipient, sender};
use crate::Core;
use crate::api::ApiError;
use crate::stub::{Stub, json as reply};

fn scenarios() -> Value {
    let raw = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/directory/scenarios.json"
    ))
    .expect("scenarios");
    serde_json::from_slice(&raw).expect("json")
}

fn first_sight() -> (Value, String) {
    let file = scenarios();
    let root = Root::from_armored(file["directorySigningKey"].as_str().unwrap()).unwrap();
    let _ = TEST_ROOT.set(root);
    let s = file["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "first-sight-pins")
        .unwrap()
        .clone();
    let address = s["requested"].as_str().unwrap().to_owned();
    let lookup = json!({
        "accountId": "4b1f2c3d-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
        "email": address,
        "fullName": "Nora Calloway",
        "publicKeyArmored": s["lookup"]["publicKeyArmored"],
        "directoryStatement": {},
        "directoryStatementRaw": s["lookup"]["directoryStatementRaw"],
        "directorySignature": s["lookup"]["directorySignature"],
    });
    (lookup, address)
}

fn trust(family: Family, request: Value) -> Value {
    thelemail_trust::call(family, &request).expect("trust")
}

fn unlock(core: &Core, account: &str) {
    let pass = uuid::Uuid::new_v4().to_string();
    let key = trust(
        Family::Testkit,
        json!({"op": "generate", "email": "ada@thelemail.test", "passphrase": pass}),
    );
    let encrypted = key["encryptedPrivateKey"].as_str().unwrap().to_owned();
    trust(
        Family::Testkit,
        json!({"op": "openSession", "accountId": account, "encryptedPrivateKey": encrypted,
               "passphrase": pass, "keyVersion": 1}),
    );
    let half = [0x33u8; 32];
    let persisted = trust(
        Family::Session,
        json!({"op": "persist", "accountId": account, "serverHalf": STANDARD.encode(half)}),
    );
    let wrapped: WrappedSecret = serde_json::from_value(persisted["wrapped"].clone()).unwrap();
    let keys = SavedKeys {
        encrypted_private_key: encrypted,
        key_version: 1,
        key_anchored: false,
        history_keys: Vec::new(),
    };
    assert!(core.keystore().restore(
        account,
        "ada@thelemail.test".to_owned(),
        &keys,
        &wrapped,
        persisted["wrapVersion"].as_i64().unwrap(),
        &half,
    ));
}

async fn rig(
    route: impl Fn(&crate::stub::Seen, usize) -> String + Send + Sync + 'static,
) -> (Stub, Arc<Core>, String) {
    let stub = Stub::start(route).await;
    let core = Arc::new(Core::with_net(Net::new(stub.config()).expect("net")));
    let account = uuid::Uuid::new_v4().to_string();
    core.auth()
        .adopt(&account, "t1", Duration::from_secs(900), None);
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    thelemail_store::migrations::migrate(&conn).unwrap();
    core.mirror().adopt_connection(&account, conn).unwrap();
    (stub, core, account)
}

const LOOKUP: &str = "/v1/accounts/lookup";

#[tokio::test]
async fn a_locked_account_is_unreachable_without_asking_the_server() {
    let (lookup, address) = first_sight();
    let body = lookup.to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    let out = recipient(&core, &account, &address, None).await;
    assert_eq!(out, Outcome::Unreachable(Unreachable::Locked));
    assert_eq!(stub.hits(LOOKUP), 0);
}

#[tokio::test]
async fn a_first_sight_pins_in_the_mirror_and_the_next_lookup_names_the_pin() {
    let (lookup, address) = first_sight();
    let body = lookup.to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);

    let Outcome::Verified(first) = recipient(&core, &account, &address, None).await else {
        panic!("first lookup did not verify")
    };
    assert!(first.verification.first_contact);
    assert_eq!(first.full_name, "Nora Calloway");
    let pinned = core
        .mirror()
        .with_conn(&account, |c| {
            seen(c, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .unwrap()
        .expect("pin");
    assert_eq!(
        pinned.key_fingerprint,
        first.verification.statement.key_fingerprint
    );

    let Outcome::Verified(again) = sender(&core, &account, &address.to_uppercase(), None).await
    else {
        panic!("second lookup did not verify")
    };
    assert!(!again.verification.first_contact);
    let bodies: Vec<Value> = stub
        .requests()
        .iter()
        .filter(|s| s.path == LOOKUP)
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    assert_eq!(bodies[0], json!({"email": address}));
    assert_eq!(
        bodies[1],
        json!({"email": address, "previousKeyFingerprint": pinned.key_fingerprint})
    );
}

#[tokio::test]
async fn a_refusal_fails_closed_and_pins_nothing() {
    let (lookup, _) = first_sight();
    let body = lookup.to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    let Outcome::Refused(r) = recipient(&core, &account, "zoe@thelemail.test", None).await else {
        panic!("a statement for another address was not refused")
    };
    assert_eq!(r.code.as_str(), "address_mismatch");
    let pinned = core
        .mirror()
        .with_conn(&account, |c| {
            seen(c, Pins::Contacts, "zoe@thelemail.test").map_err(|e| e.to_string())
        })
        .unwrap();
    assert_eq!(pinned, None);
}

#[tokio::test]
async fn server_and_missing_answers_are_never_verified() {
    let (_, address) = first_sight();
    let (_stub, core, account) = rig(|s, _| match s.body.contains("gone") {
        true => reply("404 Not Found", r#"{"error":{"code":"not_found"}}"#),
        false => reply("503 Service Unavailable", "{}"),
    })
    .await;
    unlock(&core, &account);
    assert_eq!(
        recipient(&core, &account, "gone@thelemail.test", None).await,
        Outcome::NotFound
    );
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Unreachable(Unreachable::Api(ApiError::Server { status: 503, .. }))
    ));
}

#[tokio::test]
async fn an_unreachable_server_is_unreachable() {
    let (_, address) = first_sight();
    let (stub, core, account) = rig(|_, _| String::new()).await;
    drop(stub);
    unlock(&core, &account);
    let out = recipient(&core, &account, &address, None).await;
    assert!(
        matches!(out, Outcome::Unreachable(Unreachable::Api(_))),
        "{out:?}"
    );
}

#[tokio::test]
async fn a_closed_mirror_is_unreachable_not_verified() {
    let (lookup, address) = first_sight();
    let body = lookup.to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    core.mirror().take_connection(&account);
    assert_eq!(
        recipient(&core, &account, &address, None).await,
        Outcome::Unreachable(Unreachable::Store)
    );
}
