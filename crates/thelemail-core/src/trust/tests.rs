use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::params;
use serde_json::{Value, json};
use thelemail_i18n::{Locale, set_locale};
use thelemail_keystore::{EncryptArgs, EncryptResponse};

use super::enc::{Approved, EncStatus, EncStatusTracker};
use super::tiers::TrustTier;
use super::verify::SenderKeys;
use super::{AcceptStop, accept_key_change, message, verify};
use crate::Core;
use crate::directory::tests::{rig, unlock};
use crate::directory::verify::Statement;
use crate::stub::{Seen, json as reply};

const LOOKUP: &str = "/v1/accounts/lookup";
const EXTERNAL: &str = "/v1/external-keys/lookup";
const ACCEPT: &str = "/v1/external-keys/accept";

struct Row<'a> {
    id: &'a str,
    source: &'a str,
    sender: &'a str,
    encrypted: bool,
    dmarc: Option<&'a str>,
    attested: Option<&'a str>,
}

fn insert(core: &Core, account: &str, row: &Row<'_>) {
    core.mirror()
        .with_conn(account, |conn| {
            conn.execute(
                "INSERT INTO messages (id, direction, source, mailbox_state, stored_at, \
                 sender_address, encrypted, auth_dmarc, attested_sender_address, synced_at) \
                 VALUES (?1, 'received', ?2, 'inbox', '2026-11-20T10:00:00Z', ?3, ?4, ?5, ?6, 't')",
                params![
                    row.id,
                    row.source,
                    row.sender,
                    row.encrypted as i64,
                    row.dmarc,
                    row.attested
                ],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
        })
        .expect("insert");
}

fn listed(core: &Core, account: &str, id: &str) -> Option<String> {
    core.mirror()
        .list(account, "inbox", None, None, Some(50))
        .expect("list")
        .into_iter()
        .find(|r| r.id == id)
        .and_then(|r| r.trust_tier)
}

fn external(row: &str) -> Row<'_> {
    Row {
        id: row,
        source: "inbound_external",
        sender: "ana@gmail.com",
        encrypted: false,
        dmarc: Some("pass"),
        attested: None,
    }
}

async fn tier(core: &Arc<Core>, account: &str, id: &str) -> (TrustTier, bool) {
    let derived = message(core, account, id)
        .await
        .expect("derive")
        .expect("message");
    (derived.trust.tier, derived.settled)
}

#[tokio::test]
async fn authenticated_mail_is_tiered_from_the_mirror_and_listed() {
    set_locale(Locale::En);
    let (stub, core, account) = rig(|_, _| reply("500 Internal Server Error", "{}")).await;
    insert(&core, &account, &external("m1"));
    insert(
        &core,
        &account,
        &Row {
            dmarc: Some("fail"),
            ..external("m2")
        },
    );
    insert(
        &core,
        &account,
        &Row {
            attested: Some("bounce@mailer.test"),
            ..external("m3")
        },
    );
    assert_eq!(listed(&core, &account, "m1"), None);

    assert_eq!(
        tier(&core, &account, "m1").await,
        (TrustTier::Authenticated, true)
    );
    assert_eq!(tier(&core, &account, "m2").await, (TrustTier::Failed, true));
    assert_eq!(tier(&core, &account, "m3").await, (TrustTier::Failed, true));
    assert_eq!(
        listed(&core, &account, "m1").as_deref(),
        Some("authenticated")
    );
    assert_eq!(listed(&core, &account, "m3").as_deref(), Some("failed"));
    assert!(stub.requests().is_empty());
}

#[tokio::test]
async fn an_unreachable_directory_is_shown_but_never_saved() {
    set_locale(Locale::En);
    let (stub, core, account) = rig(|_, _| reply("503 Service Unavailable", "{}")).await;
    unlock(&core, &account);
    insert(
        &core,
        &account,
        &Row {
            source: "internal",
            sender: "nora@thelemail.test",
            ..external("m1")
        },
    );
    let derived = message(&core, &account, "m1")
        .await
        .expect("derive")
        .expect("message");
    assert_eq!(derived.trust.tier, TrustTier::None);
    assert!(!derived.settled);
    assert_eq!(listed(&core, &account, "m1"), None);
    assert_eq!(stub.hits(LOOKUP), 1);
}

#[tokio::test]
async fn a_sender_without_a_key_settles_as_unverified() {
    set_locale(Locale::En);
    let (_stub, core, account) =
        rig(|_, _| reply("404 Not Found", r#"{"error":{"code":"not_found"}}"#)).await;
    unlock(&core, &account);
    insert(
        &core,
        &account,
        &Row {
            source: "internal",
            sender: "nora@thelemail.test",
            ..external("m1")
        },
    );
    assert_eq!(tier(&core, &account, "m1").await, (TrustTier::None, true));
    assert_eq!(listed(&core, &account, "m1").as_deref(), Some("none"));
}

fn sealed(core: &Core, account: &str, to: &str) -> Vec<u8> {
    match core.keystore().encrypt(EncryptArgs {
        account_id: account.to_owned(),
        recipient_public_key_armored: to.to_owned(),
        plaintext: b"From: Ada <ada@thelemail.test>\r\nSubject: hi\r\n\r\nbody".to_vec(),
        sign_with_vault_key: true,
        alias_id: None,
    }) {
        EncryptResponse::Ok { ciphertext, .. } => ciphertext,
        EncryptResponse::Err { code, .. } => panic!("encrypt: {code}"),
    }
}

fn statement(fingerprint: &str) -> Box<Statement> {
    Box::new(Statement {
        account_id: "acc".into(),
        address: "ada@thelemail.test".into(),
        issued_at: "2026-10-01T00:00:00Z".into(),
        key_algorithm: "openpgp-curve25519-v6".into(),
        key_fingerprint: fingerprint.into(),
        key_transitions: Vec::new(),
        pq_key: None,
        signing_key_fingerprint: "bb".repeat(20),
        version: 1,
    })
}

#[tokio::test]
async fn the_signature_is_checked_against_the_sender_key_on_decrypt() {
    let (_stub, core, account) = rig(|_, _| reply("500 Internal Server Error", "{}")).await;
    let key = unlock(&core, &account);
    let public = key["publicKey"].as_str().unwrap().to_owned();
    let fingerprint = key["fingerprint"].as_str().unwrap().to_lowercase();
    let ciphertext = sealed(&core, &account, &public);

    let own = SenderKeys::Directory {
        armored: public.clone(),
        pq_armored: None,
        statement: statement(&fingerprint),
    };
    let checked = verify(
        &core,
        &account,
        "ada@thelemail.test",
        &own,
        &ciphertext,
        None,
    )
    .await
    .expect("verify");
    assert!(checked.mime.starts_with(b"From: Ada"));
    let verdict = checked.verdict.expect("verdict");
    assert_eq!(verdict.state, "valid");
    assert_eq!(
        verdict.key_fingerprint_hex.as_deref(),
        Some(fingerprint.as_str())
    );

    let stranger: Value = thelemail_trust::call(
        thelemail_trust::Family::Testkit,
        &json!({"op": "generate", "email": "eve@thelemail.test", "passphrase": "p"}),
    )
    .expect("generate");
    let other = SenderKeys::Directory {
        armored: stranger["publicKey"].as_str().unwrap().to_owned(),
        pq_armored: None,
        statement: statement(stranger["fingerprint"].as_str().unwrap()),
    };
    let checked = verify(
        &core,
        &account,
        "ada@thelemail.test",
        &other,
        &ciphertext,
        None,
    )
    .await
    .expect("verify");
    assert_eq!(checked.verdict.expect("verdict").state, "unknown_key");
}

fn external_key(status: &str) -> String {
    json!({
        "address": "ana@proton.me",
        "fingerprint": "pwV4+KcFePinBXj4pwV4+KcFePg=",
        "algorithm": "ed25519",
        "armoredKey": "k",
        "source": "wkd",
        "status": status,
        "firstSeenAt": "2026-01-05T00:00:00Z",
        "previousFingerprint": "q83N"
    })
    .to_string()
}

#[tokio::test]
async fn trusting_a_changed_external_key_rederives_the_sender() {
    set_locale(Locale::En);
    let accepted = Arc::new(AtomicBool::new(false));
    let flag = accepted.clone();
    let route = move |seen: &Seen, _: usize| {
        if seen.path == ACCEPT {
            flag.store(true, Ordering::SeqCst);
        }
        let pinned = flag.load(Ordering::SeqCst);
        reply(
            "200 OK",
            &external_key(if pinned { "pinned" } else { "changed" }),
        )
    };
    let (stub, core, account) = rig(route).await;
    insert(
        &core,
        &account,
        &Row {
            sender: "ana@proton.me",
            encrypted: true,
            ..external("m1")
        },
    );
    let before = message(&core, &account, "m1")
        .await
        .expect("derive")
        .expect("message");
    assert_eq!(before.trust.tier, TrustTier::Attention);
    assert!(before.trust.action.is_some());

    assert_eq!(
        accept_key_change(&core, &account, " Ana@Proton.me ").await,
        Ok(1)
    );
    assert!(accepted.load(Ordering::SeqCst));
    assert_eq!(listed(&core, &account, "m1").as_deref(), Some("encrypted"));
    let accepts: Vec<Value> = stub
        .requests()
        .iter()
        .filter(|s| s.path == ACCEPT)
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    assert_eq!(
        accepts,
        vec![json!({"address": "ana@proton.me", "keyFingerprint": "pwV4+KcFePinBXj4pwV4+KcFePg="})]
    );
    assert!(stub.hits(EXTERNAL) >= 2);
}

#[tokio::test]
async fn nothing_to_accept_is_reported_not_guessed() {
    let (_stub, core, account) =
        rig(|_, _| reply("404 Not Found", r#"{"error":{"code":"not_found"}}"#)).await;
    unlock(&core, &account);
    assert_eq!(
        accept_key_change(&core, &account, "nora@thelemail.test").await,
        Err(AcceptStop::NothingToAccept)
    );
    assert_eq!(
        accept_key_change(&core, &account, "  ").await,
        Err(AcceptStop::NothingToAccept)
    );
}

fn enc_route() -> (
    impl Fn(&Seen, usize) -> String + Send + Sync + 'static,
    Arc<AtomicBool>,
) {
    let healed = Arc::new(AtomicBool::new(false));
    let flag = healed.clone();
    let route = move |seen: &Seen, _: usize| {
        let email = serde_json::from_str::<Value>(&seen.body)
            .ok()
            .and_then(|b| b["email"].as_str().map(str::to_owned))
            .unwrap_or_default();
        let missing = r#"{"error":{"code":"not_found"}}"#;
        match (seen.path.as_str(), email.as_str()) {
            (LOOKUP, "ines@thelemail.test") => reply(
                "200 OK",
                r#"{"accountId":"a","email":"ines@thelemail.test","publicKeyArmored":"k",
                    "directoryStatement":{},"directorySignature":"s"}"#,
            ),
            (LOOKUP, "broken@mail.test") => reply("500 Internal Server Error", "{}"),
            (LOOKUP, _) => reply("404 Not Found", missing),
            (EXTERNAL, "ana@proton.me") => reply("200 OK", &external_key("pinned")),
            (EXTERNAL, "flaky@mail.test") if !flag.swap(true, Ordering::SeqCst) => {
                reply("502 Bad Gateway", "{}")
            }
            (EXTERNAL, "flaky@mail.test") => reply("200 OK", &external_key("pinned")),
            _ => reply("404 Not Found", missing),
        }
    };
    (route, healed)
}

fn emails(list: &[&str]) -> Vec<String> {
    list.iter().map(|e| (*e).to_owned()).collect()
}

fn external_hits(stub: &crate::stub::Stub, email: &str) -> usize {
    stub.requests()
        .iter()
        .filter(|s| s.path == EXTERNAL && s.body.contains(email))
        .count()
}

#[tokio::test]
async fn a_platform_address_without_an_account_is_never_treated_as_outside_mail() {
    let (stub, core, account) = rig(|seen: &Seen, _| match seen.path.as_str() {
        LOOKUP => reply("404 Not Found", r#"{"error":{"code":"not_found"}}"#),
        _ => reply("200 OK", &external_key("planted")),
    })
    .await;
    let tracker = EncStatusTracker::new(core, account);
    let all = emails(&["nobody@temail.org", "Nobody@TheLemail.com", "bob@gmail.com"]);
    tracker.settle(&all).await;
    assert_eq!(tracker.status_for("nobody@temail.org"), EncStatus::Failed);
    assert_eq!(
        tracker.status_for("nobody@thelemail.com"),
        EncStatus::Failed
    );
    assert_eq!(tracker.status_for("bob@gmail.com"), EncStatus::Encrypted);
    assert_eq!(external_hits(&stub, "nobody"), 0);
    assert!(!tracker.approvals(&all).contains_key("nobody@temail.org"));
}

#[tokio::test]
async fn recipients_resolve_to_an_encryption_status() {
    let (route, _) = enc_route();
    let (stub, core, account) = rig(route).await;
    let tracker = EncStatusTracker::new(core, account);
    let all = emails(&[
        "ines+news@thelemail.test",
        "Ana@Proton.me",
        "bob@gmail.com",
        "broken@mail.test",
    ]);
    assert_eq!(tracker.status_for("bob@gmail.com"), EncStatus::Checking);
    tracker.settle(&all).await;

    assert_eq!(
        tracker.status_for("INES+news@thelemail.test"),
        EncStatus::Internal
    );
    assert_eq!(tracker.status_for("ana@proton.me"), EncStatus::Encrypted);
    assert_eq!(tracker.status_for("bob@gmail.com"), EncStatus::Cleartext);
    assert_eq!(tracker.status_for("broken@mail.test"), EncStatus::Failed);
    assert_eq!(external_hits(&stub, "ines"), 0);
    assert_eq!(external_hits(&stub, "broken"), 0);
    let lookups: Vec<Value> = stub
        .requests()
        .iter()
        .filter(|s| s.path == LOOKUP)
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    assert!(lookups.contains(&json!({"email": "ines@thelemail.test"})));

    let approved = tracker.approvals(&all);
    assert_eq!(approved.len(), 3);
    assert_eq!(approved.get("ana@proton.me"), Some(&Approved::Encrypted));
    assert!(!approved.contains_key("broken@mail.test"));

    tracker.settle(&emails(&["ANA@proton.me"])).await;
    assert_eq!(external_hits(&stub, "ana@proton.me"), 1);
}

#[tokio::test]
async fn a_failed_recipient_is_checked_again_and_a_pending_one_is_shared() {
    let (route, healed) = enc_route();
    let (stub, core, account) = rig(route).await;
    let tracker = EncStatusTracker::new(core, account);
    let flaky = emails(&["flaky@mail.test"]);
    tracker.settle(&flaky).await;
    assert!(healed.load(Ordering::SeqCst));
    assert_eq!(tracker.status_for("flaky@mail.test"), EncStatus::Failed);

    let first = tracker.settle(&flaky);
    let second = tracker.settle(&flaky);
    futures_util::future::join(first, second).await;
    assert_eq!(tracker.status_for("flaky@mail.test"), EncStatus::Encrypted);
    assert_eq!(external_hits(&stub, "flaky"), 2);
}
