use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_api::Net;
use thelemail_keystore::{SavedKeys, WrappedSecret};
use thelemail_store::directory::{Pins, seen};
use thelemail_store::tlog::{LogState, put_state, state as tlog_state};
use thelemail_trust::Family;

use super::codes::{DirectoryCode, TlogOutcome};
use super::roots::{Root, TEST_ROOT};
use super::tlog::{Policy, TEST_POLICY};
use super::{Outcome, Unreachable, own, recipient, sender};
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

pub(crate) fn first_sight() -> (Value, String) {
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

const ORIGIN: &str = "log.thelemail.test/keys";
const NOW_SKEW: i64 = 60;

pub(crate) struct Log {
    pub(crate) bundles: Vec<String>,
    consistency: Vec<Value>,
    states: Vec<Value>,
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn statement_text(lookup: &Value) -> String {
    let raw = STANDARD
        .decode(lookup["directoryStatementRaw"].as_str().unwrap())
        .unwrap();
    String::from_utf8(raw).unwrap()
}

pub(crate) fn log(
    lookup: &Value,
    address: &str,
    fork: bool,
    bundles: Value,
    consistency: Value,
    states: Value,
) -> Log {
    let third = if fork { "forked" } else { "ada" };
    let out = trust(
        Family::Testkit,
        json!({"op": "tlogLog", "tlog": {
            "seed": "desktop-rig",
            "entries": [
                {"label": "zoe@thelemail.test", "record": "zoe"},
                {"label": address, "record": statement_text(lookup)},
                {"label": "ada@thelemail.test", "record": third},
                {"label": "zoe@thelemail.test", "record": "zoe again"},
            ],
            "bundles": bundles,
            "consistency": consistency,
            "states": states,
        }}),
    );
    let mut policy = out["policy"].clone();
    policy["mode"] = json!("enforce");
    let _ = TEST_POLICY.set(Policy::parse(&policy.to_string()).expect("policy"));
    Log {
        bundles: serde_json::from_value(out["bundles"].clone()).unwrap(),
        consistency: serde_json::from_value(out["consistency"].clone()).unwrap(),
        states: serde_json::from_value(out["states"].clone()).unwrap(),
    }
}

pub(crate) fn bundle(size: u64) -> Value {
    json!({"index": 1, "size": size, "cosignedAt": now_unix() - NOW_SKEW, "witnesses": 2})
}

pub(crate) fn with_proof(lookup: &Value, proof: &str, consistency: Option<&Value>) -> Value {
    let mut l = lookup.clone();
    l["tlogProof"] = json!(proof);
    if let Some(c) = consistency {
        l["tlogConsistency"] = c.clone();
    }
    l
}

fn stored(core: &Core, account: &str) -> Option<LogState> {
    core.mirror()
        .with_conn(account, |c| {
            tlog_state(c, ORIGIN).map_err(|e| e.to_string())
        })
        .unwrap()
}

fn store_state(core: &Core, account: &str, state: &Value) {
    let next = LogState {
        origin: ORIGIN.into(),
        tree_size: state["treeSize"].as_u64().unwrap(),
        root_hash: STANDARD
            .decode(state["rootHash"].as_str().unwrap())
            .unwrap(),
        updated_at: 1,
    };
    core.mirror()
        .with_conn(account, |c| put_state(c, &next).map_err(|e| e.to_string()))
        .unwrap();
}

fn pinned(core: &Core, account: &str, address: &str) -> bool {
    core.mirror()
        .with_conn(account, |c| {
            seen(c, Pins::Contacts, address).map_err(|e| e.to_string())
        })
        .unwrap()
        .is_some()
}

fn trust(family: Family, request: Value) -> Value {
    thelemail_trust::call(family, &request).expect("trust")
}

pub(crate) fn unlock(core: &Core, account: &str) -> Value {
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
        internal_pq: None,
    };
    assert!(core.keystore().restore(
        account,
        "ada@thelemail.test".to_owned(),
        &keys,
        &wrapped,
        persisted["wrapVersion"].as_i64().unwrap(),
        &half,
    ));
    key
}

pub(crate) async fn rig(
    route: impl Fn(&crate::stub::Seen, usize) -> String + Send + Sync + 'static,
) -> (Stub, Arc<Core>, String) {
    rig_as(route, uuid::Uuid::new_v4().to_string()).await
}

pub(crate) async fn rig_as(
    route: impl Fn(&crate::stub::Seen, usize) -> String + Send + Sync + 'static,
    account: String,
) -> (Stub, Arc<Core>, String) {
    let stub = Stub::start(move |seen, hit| match seen.path.as_str() {
        "/v1/me/product-keys/app" => reply("200 OK", r#"{"head":null}"#),
        _ => route(seen, hit),
    })
    .await;
    let core = Arc::new(Core::with_net(Net::new(stub.config()).expect("net")));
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
async fn a_first_sight_pins_in_the_mirror_and_the_next_lookup_keeps_the_pin_to_itself() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);

    let Outcome::Verified(first) = recipient(&core, &account, &address, None).await else {
        panic!("first lookup did not verify")
    };
    assert!(first.verification.first_contact);
    assert_eq!(first.full_name, "Nora Calloway");
    assert!(matches!(
        first.verification.tlog,
        TlogOutcome::Verified {
            tree_size: 4,
            leaf_index: 1,
            valid_witness_count: 2,
            witness_threshold: 2,
            ..
        }
    ));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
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
    assert_eq!(bodies[1], json!({"email": address, "tlogSince": 4}));
}

async fn pinned_then(
    change: impl FnOnce(&mut thelemail_store::directory::SeenRecord),
) -> (
    Stub,
    Arc<Core>,
    String,
    String,
    thelemail_store::directory::SeenRecord,
) {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    let Outcome::Verified(_) = recipient(&core, &account, &address, None).await else {
        panic!("first lookup did not verify")
    };
    let mut pin = core
        .mirror()
        .with_conn(&account, |c| {
            seen(c, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .unwrap()
        .expect("pin");
    change(&mut pin);
    let stored = pin.clone();
    core.mirror()
        .with_conn(&account, |c| {
            thelemail_store::directory::upsert_seen(c, Pins::Contacts, &stored)
                .map_err(|e| e.to_string())
        })
        .unwrap();
    (stub, core, account, address, pin)
}

#[tokio::test]
async fn the_same_key_under_another_account_asks_first_and_keeps_the_pin() {
    let other = "00000000-0000-4000-8000-000000000000";
    let (_stub, core, account, address, before) = pinned_then(|p| {
        p.account_id = Some(other.to_owned());
        p.pq_key_fingerprint = Some("dd".repeat(32));
    })
    .await;

    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("an account change was not refused")
    };
    assert_eq!(r.code, DirectoryCode::FingerprintChanged);
    assert_eq!(
        r.details.transition,
        Some(super::codes::TransitionState::AccountChanged)
    );
    assert!(r.details.post_quantum_lost);
    let crate::trust::RecipientBlock::KeyChange(change) =
        crate::trust::RecipientBlock::refused(&r, &address, "")
    else {
        panic!("an account change is not a key change prompt")
    };
    assert!(change.post_quantum_lost);
    let kept = core
        .mirror()
        .with_conn(&account, |c| {
            seen(c, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .unwrap()
        .expect("pin");
    assert_eq!(kept.account_id.as_deref(), Some(other));
    assert_eq!(kept.pq_key_fingerprint, before.pq_key_fingerprint);

    let accepted = before.key_fingerprint.clone();
    let Outcome::Verified(v) = recipient(&core, &account, &address, Some(accepted.as_str())).await
    else {
        panic!("an accepted account change did not verify")
    };
    let moved = core
        .mirror()
        .with_conn(&account, |c| {
            seen(c, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .unwrap()
        .expect("pin");
    assert_eq!(
        moved.account_id.as_deref(),
        Some(v.verification.statement.account_id.as_str())
    );
}

#[tokio::test]
async fn a_pin_that_no_longer_matches_is_named_only_in_a_second_lookup() {
    let stale = "ee".repeat(32);
    let pinned_key = stale.clone();
    let (stub, core, account, address, _) = pinned_then(move |p| {
        p.key_fingerprint = pinned_key;
        p.version = p.version.saturating_sub(1);
    })
    .await;
    let before = stub.hits(LOOKUP);

    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a changed key was not refused")
    };
    assert_eq!(r.code, DirectoryCode::FingerprintChanged);
    let bodies: Vec<Value> = stub
        .requests()
        .iter()
        .filter(|s| s.path == LOOKUP)
        .skip(before)
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].get("previousKeyFingerprint").is_none());
    assert_eq!(bodies[1]["previousKeyFingerprint"], json!(stale));
}

#[tokio::test]
async fn a_lookup_without_a_proof_is_refused_and_pins_nothing() {
    let (lookup, address) = first_sight();
    log(&lookup, &address, false, json!([]), json!([]), json!([]));
    let body = lookup.to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("an unlogged statement was not refused")
    };
    assert_eq!(r.code, DirectoryCode::TlogProofMissing);
    assert_eq!(r.details.log_origin.as_deref(), Some(ORIGIN));
    assert!(matches!(
        r.tlog,
        Some(TlogOutcome::Failed {
            code: DirectoryCode::TlogProofMissing,
            ..
        })
    ));
    assert!(!pinned(&core, &account, &address));
    assert_eq!(stored(&core, &account), None);
}

#[tokio::test]
async fn growth_with_an_inline_proof_advances_the_stored_tree() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([{"from": 2, "to": 4}]),
        json!([2]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], Some(&logged.consistency[0])).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Verified(_)
    ));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
    let first: Value = serde_json::from_str(&stub.requests()[0].body).unwrap();
    assert_eq!(first["tlogSince"], json!(2));
    assert_eq!(stub.hits(LOOKUP), 1);
}

#[tokio::test]
async fn a_missing_consistency_proof_is_fetched_once_from_the_accepted_size() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([{"from": 3, "to": 4}]),
        json!([3]),
    );
    let plain = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let refetched =
        with_proof(&lookup, &logged.bundles[0], Some(&logged.consistency[0])).to_string();
    let (stub, core, account) = rig(move |_, n| match n {
        1 => reply("200 OK", &plain),
        _ => reply("200 OK", &refetched),
    })
    .await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Verified(_)
    ));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
    let bodies: Vec<Value> = stub
        .requests()
        .iter()
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[1], json!({"email": address, "tlogSince": 3}));
}

#[tokio::test]
async fn growth_with_no_proof_even_after_asking_again_is_refused() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([3]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("growth without a consistency proof was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogConsistencyUnavailable);
    assert_eq!(r.details.tree_size, Some(4));
    assert_eq!(r.details.previous_tree_size, Some(3));
    assert_eq!(stub.hits(LOOKUP), 2);
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(3));
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn a_failed_refetch_is_unreachable_not_refused() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([3]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let (stub, core, account) = rig(move |_, n| match n {
        1 => reply("200 OK", &body),
        _ => reply("503 Service Unavailable", "{}"),
    })
    .await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Unreachable(Unreachable::Api(ApiError::Server { status: 503, .. }))
    ));
    assert_eq!(stub.hits(LOOKUP), 2);
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(3));
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn a_rollback_fails_closed_and_keeps_the_accepted_tree() {
    let (lookup, address) = first_sight();
    let honest = log(&lookup, &address, false, json!([]), json!([]), json!([4]));
    let forked = log(
        &lookup,
        &address,
        true,
        json!([bundle(3)]),
        json!([{"from": 3, "to": 4}]),
        json!([]),
    );
    let body = with_proof(&lookup, &forked.bundles[0], Some(&forked.consistency[0])).to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    store_state(&core, &account, &honest.states[0]);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a rolled-back tree was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogTreeRolledBack);
    assert_eq!(r.details.tree_size, Some(3));
    assert_eq!(r.details.previous_tree_size, Some(4));
    let kept = stored(&core, &account).unwrap();
    assert_eq!(kept.tree_size, 4);
    assert_eq!(
        kept.root_hash,
        STANDARD
            .decode(honest.states[0]["rootHash"].as_str().unwrap())
            .unwrap()
    );
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn a_fork_at_the_accepted_size_fails_closed() {
    let (lookup, address) = first_sight();
    let honest = log(&lookup, &address, false, json!([]), json!([]), json!([3]));
    let forked = log(
        &lookup,
        &address,
        true,
        json!([bundle(3)]),
        json!([]),
        json!([]),
    );
    let body = with_proof(&lookup, &forked.bundles[0], None).to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    store_state(&core, &account, &honest.states[0]);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a forked checkpoint was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogCheckpointConflict);
    assert_eq!(r.details.previous_tree_size, Some(3));
    assert_eq!(
        stored(&core, &account).unwrap().root_hash,
        STANDARD
            .decode(honest.states[0]["rootHash"].as_str().unwrap())
            .unwrap()
    );
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn an_older_consistent_checkpoint_verifies_without_moving_back() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(2)]),
        json!([{"from": 2, "to": 4}]),
        json!([4]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], Some(&logged.consistency[0])).to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    let Outcome::Verified(found) = recipient(&core, &account, &address, None).await else {
        panic!("an older consistent checkpoint was refused")
    };
    assert!(matches!(
        found.verification.tlog,
        TlogOutcome::Verified {
            tree_size: 2,
            leaf_index: 1,
            ..
        }
    ));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}

#[tokio::test]
async fn the_own_statement_is_checked_against_the_log() {
    let (lookup, address) = first_sight();
    log(&lookup, &address, false, json!([]), json!([]), json!([]));
    let statement: Value = serde_json::from_str(&statement_text(&lookup)).unwrap();
    let body = lookup.to_string();
    let owner = statement["accountId"].as_str().unwrap().to_owned();
    let (_stub, core, account) = rig_as(move |_, _| reply("200 OK", &body), owner).await;
    unlock(&core, &account);
    let out = own(
        &core,
        &account,
        &address,
        statement["keyFingerprint"].as_str().unwrap(),
        None,
    )
    .await;
    assert!(
        matches!(
            &out,
            Outcome::Verified(super::verify::OwnStatement::Pending {
                code: DirectoryCode::TlogProofMissing,
                ..
            })
        ),
        "{out:?}"
    );
}

#[tokio::test]
async fn a_refusal_fails_closed_and_pins_nothing() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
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
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let body = with_proof(&lookup, &logged.bundles[0], None).to_string();
    let (_stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    unlock(&core, &account);
    core.mirror().take_connection(&account);
    assert_eq!(
        recipient(&core, &account, &address, None).await,
        Outcome::Unreachable(Unreachable::Store)
    );
}

#[tokio::test]
async fn read_delegates_outside_the_log_are_dropped() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let (_stub, core, account) = rig(|_, _| reply("503 Service Unavailable", "{}")).await;
    let delegate = |id: &str| super::VerifiedReadDelegate {
        id: id.to_owned(),
        public_key_armored: format!("key {id}"),
    };
    let canonical = statement_text(&lookup).into_bytes();
    let kept = super::read_delegates(
        &core,
        &account,
        &address.to_uppercase(),
        vec![
            (
                delegate("logged"),
                canonical.clone(),
                Some(logged.bundles[0].clone()),
            ),
            (delegate("unlogged"), canonical.clone(), None),
            (
                delegate("other-bytes"),
                b"{}".to_vec(),
                Some(logged.bundles[0].clone()),
            ),
        ],
    )
    .await;
    assert_eq!(kept, vec![delegate("logged")]);
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}

#[tokio::test]
async fn concurrent_lookups_never_move_the_accepted_tree_back() {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(3), bundle(4)]),
        json!([{"from": 2, "to": 3}, {"from": 2, "to": 4}, {"from": 3, "to": 4}]),
        json!([2]),
    );
    let at3 = with_proof(&lookup, &logged.bundles[0], Some(&logged.consistency[0])).to_string();
    let at4 = with_proof(&lookup, &logged.bundles[1], Some(&logged.consistency[1])).to_string();
    let bridge = with_proof(&lookup, &logged.bundles[1], Some(&logged.consistency[2])).to_string();
    let (_stub, core, account) = rig(move |seen, n| {
        let since = serde_json::from_str::<Value>(&seen.body).unwrap()["tlogSince"].as_u64();
        match (since, n) {
            (Some(2), 1) => reply("200 OK", &at3),
            (Some(2), _) => reply("200 OK", &at4),
            _ => reply("200 OK", &bridge),
        }
    })
    .await;
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    let (a, b) = tokio::join!(
        recipient(&core, &account, &address, None),
        recipient(&core, &account, &address, None)
    );
    assert!(matches!(a, Outcome::Verified(_)), "{a:?}");
    assert!(matches!(b, Outcome::Verified(_)), "{b:?}");
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}
