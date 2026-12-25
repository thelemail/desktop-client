mod support;

use base64::Engine as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::*;
use thelemail_keystore::*;

const SEARCH_VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/productkeys/search-keys-v1.json"
);
const SEARCH_VECTORS_DIGEST: &str =
    "740fa7ffc3b3219600f8848c24651ebe6a3ec0f490618d42d6f64aba9ce7df92";

fn bytes(v: &Value) -> Vec<u8> {
    b64().decode(v.as_str().unwrap_or("")).expect("base64")
}

#[test]
fn search_key_vectors_from_trust_pass_through_the_c_abi() {
    let raw = std::fs::read(SEARCH_VECTORS).expect("read vectors");
    assert_eq!(hex::encode(Sha256::digest(&raw)), SEARCH_VECTORS_DIGEST);
    let file: Value = serde_json::from_slice(&raw).expect("parse vectors");
    let mut runs = 0;
    for section in [
        "searchRootBundles",
        "artifacts",
        "buckets",
        "dbKeys",
        "historyKeys",
    ] {
        for case in file[section].as_array().expect("section") {
            let name = case["name"].as_str().unwrap_or(section);
            let out =
                testkit(json!({"op": "searchKeysVector", "section": section, "vector": case}));
            runs += 1;
            if let Some(code) = case.get("error").and_then(Value::as_str) {
                assert_eq!(out["error"], code, "{name}");
                continue;
            }
            let got = &out["result"];
            match section {
                "searchRootBundles" => {
                    assert_eq!(got["generationId"], case["generationId"], "{name}");
                    assert_eq!(got["bundleId"], case["bundleId"], "{name}");
                    assert_eq!(got["root"], case["root"], "{name}");
                }
                "artifacts" => {
                    assert_eq!(bytes(&got["payload"]), bytes(&case["payload"]), "{name}");
                    assert_eq!(got["size"], case["size"], "{name}");
                    assert_eq!(bytes(&got["sealed"]), bytes(&case["artifact"]), "{name}");
                }
                "buckets" => assert_eq!(got["size"], case["size"]),
                _ => assert_eq!(got["key"], case["key"], "{name}"),
            }
        }
    }
    assert_eq!(runs, 64);
}

fn unlocked_with_product_keys() -> (Keystore, String) {
    let ks = Keystore::new();
    let (account_id, fixture) = open_product_keys_account(&ks);
    let list: AccountKeyList =
        serde_json::from_value(fixture["accountKeys"].clone()).expect("key list");
    let loaded = serde_json::to_value(
        ks.load_account_keys(LoadAccountKeysArgs::from_list(&account_id, list)),
    )
    .unwrap();
    assert_eq!(loaded["ok"], true, "{loaded}");
    let read = ks
        .read_product_keys(
            &account_id,
            &fixture["productKeys"],
            &fixture["rootDescriptor"],
            fixture["productBundles"].as_array().unwrap(),
            None,
        )
        .expect("read product keys");
    assert!(read.refused.is_none(), "{:?}", read.refused);
    (ks, account_id)
}

fn document(source_id: &str) -> ArtifactContext {
    ArtifactContext {
        kind: ArtifactKind::Document,
        source_kind: SourceKind::Message,
        source_id: source_id.to_owned(),
        content_revision: 4,
        component_epoch: 1,
        extraction_revision: 2,
    }
}

#[test]
fn a_search_generation_seals_opens_and_keys_through_the_keystore() {
    let (ks, account_id) = unlocked_with_product_keys();
    let minted = ks.open_search_root(&account_id, None).expect("mint");
    let bundle = minted.minted_bundle.clone().expect("minted bundle");
    let reopened = ks
        .open_search_root(&account_id, Some(&bundle))
        .expect("reopen");
    assert!(reopened.minted_bundle.is_none());
    assert_eq!(
        reopened.session.generation_id(),
        minted.session.generation_id()
    );

    let payload = b"parts of one message";
    let artifact = minted
        .session
        .seal_artifact(&document("m-1"), payload)
        .expect("seal");
    assert_eq!(artifact.len(), 4096);
    assert_eq!(&artifact[..4], b"TSA1");
    let opened = reopened
        .session
        .open_artifact(&document("m-1"), &artifact)
        .expect("open");
    assert_eq!(opened.as_slice(), payload);
    assert_eq!(
        reopened
            .session
            .open_artifact(&document("m-2"), &artifact)
            .unwrap_err()
            .refusal(),
        Some(SearchRefusal::Invalid)
    );
    let big = vec![0u8; 16 << 20];
    assert_eq!(
        minted
            .session
            .seal_artifact(&document("m-1"), &big)
            .unwrap_err()
            .refusal(),
        Some(SearchRefusal::TooLarge)
    );

    let salt = [3u8; 32];
    let key = minted.session.db_key(&salt).expect("db key");
    assert_eq!(*key, *reopened.session.db_key(&salt).expect("db key again"));
    assert_ne!(
        *key,
        *minted.session.history_key(&salt).expect("history key")
    );
    let other = ks
        .open_search_root(&account_id, None)
        .expect("second generation");
    assert_ne!(*key, *other.session.db_key(&salt).expect("other db key"));

    let mut tampered = bundle.clone();
    let mid = tampered.len() / 2;
    tampered[mid] ^= 1;
    assert_eq!(
        ks.open_search_root(&account_id, Some(&tampered))
            .unwrap_err()
            .refusal(),
        Some(SearchRefusal::Invalid)
    );

    ks.lock(&account_id);
    assert_eq!(
        minted.session.db_key(&salt).unwrap_err().refusal(),
        Some(SearchRefusal::Locked)
    );
    assert_eq!(
        ks.open_search_root(&account_id, Some(&bundle))
            .unwrap_err()
            .refusal(),
        Some(SearchRefusal::Locked)
    );
}

#[test]
fn a_dropped_session_is_closed() {
    let (ks, account_id) = unlocked_with_product_keys();
    let opened = ks.open_search_root(&account_id, None).expect("mint");
    let session = opened.session.id().to_owned();
    drop(opened);
    let out = thelemail_trust::call::<Value>(
        thelemail_trust::Family::Search,
        &json!({"op": "dbKey", "accountId": account_id, "session": session, "salt": b64().encode([0u8; 32])}),
    )
    .expect("call");
    assert_eq!(out["refused"], "no_session");
}

#[test]
fn search_needs_product_keys_read_first() {
    let ks = Keystore::new();
    let (account_id, _) = open_product_keys_account(&ks);
    assert_eq!(
        ks.open_search_root(&account_id, None)
            .unwrap_err()
            .refusal(),
        Some(SearchRefusal::Unavailable)
    );
}
