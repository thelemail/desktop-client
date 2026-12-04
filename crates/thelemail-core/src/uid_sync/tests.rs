use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_keystore::{SavedKeys, WrappedSecret};
use thelemail_trust::Family;

use super::*;
use crate::stub::{Seen, error, json as reply, no_content};

fn trust(family: Family, request: Value) -> Value {
    thelemail_trust::call(family, &request).unwrap()
}

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../fixtures/keyhistory/introduced.json"
    ))
    .unwrap()
}

fn open(core: &Core, f: &Value) {
    let account = f["accountId"].as_str().unwrap();
    let encrypted = f["encryptedPrivateKey"].as_str().unwrap();
    trust(
        Family::Testkit,
        json!({"op": "openSession", "accountId": account, "encryptedPrivateKey": encrypted,
               "passphrase": f["passphrase"], "keyVersion": 1}),
    );
    let half = [0x33u8; 32];
    let persisted = trust(
        Family::Session,
        json!({"op": "persist", "accountId": account, "serverHalf": STANDARD.encode(half)}),
    );
    let wrapped: WrappedSecret = serde_json::from_value(persisted["wrapped"].clone()).unwrap();
    let keys = SavedKeys {
        encrypted_private_key: encrypted.to_owned(),
        key_version: 1,
        key_anchored: false,
        history_keys: Vec::new(),
        internal_pq: None,
    };
    assert!(core.keystore().restore(
        account,
        f["email"].as_str().unwrap().to_owned(),
        &keys,
        &wrapped,
        persisted["wrapVersion"].as_i64().unwrap(),
        &half,
    ));
}

fn emails_of(armored: &str) -> Value {
    trust(Family::Keys, json!({"op": "inspect", "armored": armored}))["emails"].clone()
}

fn uploads(seen: &[Seen]) -> Vec<Value> {
    seen.iter()
        .filter(|s| s.method == "PUT" && s.path == "/v1/me/keys")
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect()
}

#[test]
fn personal_addresses_go_primary_first_and_shared_ones_stay_out() {
    let a = |email: &str, primary: bool, shared: bool| AccountAddress {
        email: email.into(),
        is_primary: primary,
        shared,
        ..Default::default()
    };
    let list = [
        a("b@x.test", false, false),
        a("team@x.test", false, true),
        a("a@x.test", true, false),
    ];
    assert_eq!(
        personal_emails_primary_first(&list),
        ["a@x.test", "b@x.test"]
    );
    assert_eq!(
        signature(&[" B@x.test".into(), "a@x.test".into(), "b@x.test".into()]),
        "a@x.test,b@x.test"
    );
}

#[tokio::test]
async fn new_addresses_are_published_and_a_failed_upload_is_retried() {
    let f = fixture();
    let introduced = f["introduced"].as_str().unwrap().to_owned();
    let puts = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = puts.clone();
    let (stub, core, account) = crate::directory::tests::rig_as(
        move |seen, _| match (seen.method.as_str(), seen.path.as_str()) {
            ("GET", p) if p.starts_with("/v1/me/crypto-state?limit=128&keyScope=external") => {
                reply(
                    "200 OK",
                    &json!({"history": {"events": [introduced], "nextCursor": null}}).to_string(),
                )
            }
            ("PUT", "/v1/me/keys") => match counted.fetch_add(1, Ordering::SeqCst) {
                0 => error("503 Service Unavailable", "unavailable"),
                1 => no_content(),
                _ => error("409 Conflict", "account_key_stale"),
            },
            _ => error("500 Internal Server Error", "internal"),
        },
        f["accountId"].as_str().unwrap().to_owned(),
    )
    .await;
    open(&core, &f);
    let emails = vec![
        "orla@thelemail.test".to_owned(),
        "hello@abbaye.test".to_owned(),
    ];

    publish(&core, &account, &emails).await;
    let sent = uploads(&stub.requests());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].get("scope"), None);
    assert_eq!(
        emails_of(sent[0]["publicKeyArmored"].as_str().unwrap()),
        json!(emails)
    );

    publish(&core, &account, &emails).await;
    let sent = uploads(&stub.requests());
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1], sent[0]);

    publish(&core, &account, &emails).await;
    assert_eq!(uploads(&stub.requests()).len(), 2);

    let more = vec![
        emails[0].clone(),
        emails[1].clone(),
        "third@abbaye.test".to_owned(),
    ];
    publish(&core, &account, &more).await;
    let seen = stub.requests();
    assert_eq!(uploads(&seen).len(), 3);
    assert!(
        seen.iter()
            .any(|s| s.method == "GET" && s.path == "/v1/me/keys")
    );
    assert_eq!(puts.load(Ordering::SeqCst), 3);
}
