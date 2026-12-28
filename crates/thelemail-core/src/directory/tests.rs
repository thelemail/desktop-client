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
use super::tlog::{Access, LoggedHead, Policy};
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
    policy: Policy,
    pub(crate) proof: String,
    checkpoint: String,
    tiles: std::collections::HashMap<String, String>,
    states: Vec<Value>,
}

impl Log {
    pub(crate) fn serve(&self, stub: &Stub, core: &Core) {
        core.log().follow(self.policy.clone());
        let mut files: std::collections::HashMap<String, Vec<u8>> = self
            .tiles
            .iter()
            .map(|(path, data)| (format!("/{path}"), STANDARD.decode(data).unwrap()))
            .collect();
        files.insert("/checkpoint".to_owned(), self.checkpoint.clone().into());
        stub.serve(files);
    }

    fn label_proof(&self) -> &str {
        self.proof
            .lines()
            .find_map(|l| l.strip_prefix("extra "))
            .unwrap()
    }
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

pub(crate) fn log(lookup: &Value, address: &str) -> Log {
    log_of(&entries(lookup, address, "ada"), 4, &[])
}

fn entries(lookup: &Value, address: &str, third: &str) -> Vec<(String, String)> {
    [
        ("zoe@thelemail.test", "zoe"),
        (address, &statement_text(lookup)),
        ("ada@thelemail.test", third),
        ("zoe@thelemail.test", "zoe again"),
    ]
    .map(|(label, record)| (label.to_owned(), record.to_owned()))
    .to_vec()
}

fn log_of(entries: &[(String, String)], size: u64, states: &[u64]) -> Log {
    let cosigned = json!({"size": size, "cosignedAt": now_unix() - NOW_SKEW, "witnesses": 3});
    let mut bundle = cosigned.clone();
    bundle["index"] = json!(1);
    let out = trust(
        Family::Testkit,
        json!({"op": "tlogLog", "tlog": {
            "seed": "desktop-rig",
            "entries": entries
                .iter()
                .map(|(label, record)| json!({"label": label, "record": record}))
                .collect::<Vec<_>>(),
            "bundles": [bundle],
            "checkpoints": [cosigned],
            "tiles": [size],
            "states": states,
        }}),
    );
    let mut policy = out["policy"].clone();
    policy["mode"] = json!("enforce");
    Log {
        policy: Policy::parse(&policy.to_string()).expect("policy"),
        proof: out["bundles"][0].as_str().unwrap().to_owned(),
        checkpoint: out["checkpoints"][0].as_str().unwrap().to_owned(),
        tiles: serde_json::from_value(out["tiles"][0].clone()).unwrap(),
        states: serde_json::from_value(out["states"].clone()).unwrap(),
    }
}

pub(crate) fn with_proof(lookup: &Value, log: &Log) -> Value {
    let mut l = lookup.clone();
    l["tlogProof"] = json!(log.proof);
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
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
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
            valid_witness_count: 3,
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
    assert_eq!(bodies[1], json!({"email": address}));
    assert_eq!(stub.reads("/checkpoint"), 1);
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
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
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
    let logged = log(&lookup, &address);
    let body = lookup.to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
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
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}

#[tokio::test]
async fn growth_from_the_accepted_tree_advances_the_stored_tree() {
    let (lookup, address) = first_sight();
    let logged = log_of(&entries(&lookup, &address, "ada"), 4, &[2]);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
    unlock(&core, &account);
    store_state(&core, &account, &logged.states[0]);
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Verified(_)
    ));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
    assert_eq!(stub.hits(LOOKUP), 1);
}

#[tokio::test]
async fn a_log_that_cannot_be_read_is_unreachable_not_refused() {
    let (lookup, address) = first_sight();
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        LOOKUP => reply("200 OK", &body),
        _ => reply("503 Service Unavailable", "{}"),
    })
    .await;
    logged.serve(&stub, &core);
    stub.serve(Default::default());
    unlock(&core, &account);
    assert_eq!(
        recipient(&core, &account, &address, None).await,
        Outcome::Unreachable(Unreachable::Log(DirectoryCode::TlogIndexUnavailable))
    );
    assert!(!pinned(&core, &account, &address));
    assert_eq!(stored(&core, &account), None);

    logged.serve(&stub, &core);
    assert!(matches!(
        recipient(&core, &account, &address, None).await,
        Outcome::Verified(_)
    ));
}

#[tokio::test]
async fn a_newer_entry_the_server_does_not_show_is_refused() {
    let (lookup, address) = first_sight();
    let mut newer = entries(&lookup, &address, "ada");
    newer.push((address.clone(), "a later record".to_owned()));
    let logged = log_of(&newer, 5, &[]);
    let body = with_proof(&lookup, &logged).to_string();
    let raw = lookup["directoryStatementRaw"].clone();
    let signature = lookup["directorySignature"].clone();
    let shown = json!({"records": [{"index": 1, "record": raw, "signature": signature}]});
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        LOOKUP => reply("200 OK", &body),
        _ => reply("200 OK", &shown.to_string()),
    })
    .await;
    logged.serve(&stub, &core);
    unlock(&core, &account);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a hidden newer record was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogRecordsIncomplete);
    let asked = stub
        .requests()
        .into_iter()
        .find(|s| s.path == "/v1/accounts/lookup/records")
        .expect("records were asked for");
    assert_eq!(
        serde_json::from_str::<Value>(&asked.body).unwrap(),
        json!({"email": address})
    );
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn a_rollback_fails_closed_and_keeps_the_accepted_tree() {
    let (lookup, address) = first_sight();
    let honest = log_of(&entries(&lookup, &address, "ada"), 4, &[4]);
    let forked = log_of(&entries(&lookup, &address, "forked"), 3, &[]);
    let body = with_proof(&lookup, &honest).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    honest.serve(&stub, &core);
    unlock(&core, &account);
    let at = Access::of(&core, &account);
    core.log().sync(at, Duration::ZERO).await.expect("sync");
    forked.serve(&stub, &core);
    core.log()
        .sync(at, Duration::ZERO)
        .await
        .expect_err("a forked tree was accepted");
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a rolled-back tree was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogTreeRolledBack);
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
async fn a_fork_of_the_accepted_tree_fails_closed_on_a_new_index() {
    let (lookup, address) = first_sight();
    let honest = log_of(&entries(&lookup, &address, "ada"), 4, &[3]);
    let forked = log_of(&entries(&lookup, &address, "forked"), 4, &[]);
    let body = with_proof(&lookup, &forked).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    forked.serve(&stub, &core);
    unlock(&core, &account);
    store_state(&core, &account, &honest.states[0]);
    let Outcome::Refused(r) = recipient(&core, &account, &address, None).await else {
        panic!("a forked log was accepted")
    };
    assert_eq!(r.code, DirectoryCode::TlogConsistencyInvalid);
    assert_eq!(r.details.previous_tree_size, Some(3));
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(3));
    assert!(!pinned(&core, &account, &address));
}

#[tokio::test]
async fn an_account_head_is_checked_against_the_log() {
    let (lookup, address) = first_sight();
    let account = uuid::Uuid::new_v4().to_string();
    let mut others = entries(&lookup, &address, "ada");
    let absent = log_of(&others, 4, &[]);
    others[1] = (format!("account-state/{account}"), "head".to_owned());
    let present = log_of(&others, 4, &[]);
    let proof = present.label_proof().to_owned();
    let (stub, core, account) =
        rig_as(|_, _| reply("503 Service Unavailable", "{}"), account).await;
    let at = Access::of(&core, &account);
    let none = |label_proof: Option<String>| LoggedHead {
        label_proof,
        ..LoggedHead::default()
    };
    present.serve(&stub, &core);
    assert_eq!(
        core.log().check_head(at, none(None)).await,
        Err(DirectoryCode::TlogProofMissing)
    );
    assert_eq!(
        core.log().check_head(at, none(Some(proof.clone()))).await,
        Err(DirectoryCode::TlogNotCurrent)
    );

    let (stub, core, account) =
        rig_as(|_, _| reply("503 Service Unavailable", "{}"), account).await;
    absent.serve(&stub, &core);
    assert_eq!(
        core.log()
            .check_head(Access::of(&core, &account), none(Some(proof)))
            .await,
        Ok(())
    );
}

#[tokio::test]
async fn the_own_statement_is_checked_against_the_log() {
    let (lookup, address) = first_sight();
    let logged = log(&lookup, &address);
    let statement: Value = serde_json::from_str(&statement_text(&lookup)).unwrap();
    let body = lookup.to_string();
    let owner = statement["accountId"].as_str().unwrap().to_owned();
    let (stub, core, account) = rig_as(move |_, _| reply("200 OK", &body), owner).await;
    logged.serve(&stub, &core);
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
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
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
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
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
    let logged = log(&lookup, &address);
    let (stub, core, account) = rig(|_, _| reply("503 Service Unavailable", "{}")).await;
    logged.serve(&stub, &core);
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
                Some(logged.proof.clone()),
            ),
            (delegate("unlogged"), canonical.clone(), None),
            (
                delegate("other-bytes"),
                b"{}".to_vec(),
                Some(logged.proof.clone()),
            ),
        ],
    )
    .await;
    assert_eq!(kept, vec![delegate("logged")]);
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}

#[tokio::test]
async fn concurrent_lookups_share_one_synchronization() {
    let (lookup, address) = first_sight();
    let logged = log(&lookup, &address);
    let body = with_proof(&lookup, &logged).to_string();
    let (stub, core, account) = rig(move |_, _| reply("200 OK", &body)).await;
    logged.serve(&stub, &core);
    unlock(&core, &account);
    let (a, b) = tokio::join!(
        recipient(&core, &account, &address, None),
        recipient(&core, &account, &address, None)
    );
    assert!(matches!(a, Outcome::Verified(_)), "{a:?}");
    assert!(matches!(b, Outcome::Verified(_)), "{b:?}");
    assert_eq!(stub.reads("/checkpoint"), 1);
    assert_eq!(stored(&core, &account).map(|s| s.tree_size), Some(4));
}
