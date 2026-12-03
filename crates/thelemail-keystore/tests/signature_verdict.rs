mod support;

use support::*;
use thelemail_keystore::*;

struct Account {
    id: String,
    ks: Keystore,
    key: Key,
}

fn account() -> Account {
    let id = new_account_id();
    let pass = Pass::generate();
    let key = generate(&pass, EMAIL);
    let ks = Keystore::new();
    open_with_passphrase(&ks, &id, &pass, &key, 0);
    Account { id, ks, key }
}

fn sealed(a: &Account, sign: bool) -> Vec<u8> {
    match a.ks.encrypt(EncryptArgs {
        account_id: a.id.clone(),
        recipient_public_key_armored: a.key.public_key_armored.clone(),
        plaintext: b"Subject: hi\r\n\r\nbody".to_vec(),
        sign_with_vault_key: sign,
        alias_id: None,
    }) {
        EncryptResponse::Ok { ciphertext, .. } => ciphertext,
        EncryptResponse::Err { code, .. } => panic!("encrypt: {code}"),
    }
}

fn open(a: &Account, ciphertext: &[u8], keys: &[String]) -> Option<SignatureVerdict> {
    open_since(a, ciphertext, keys, None)
}

fn open_since(
    a: &Account,
    ciphertext: &[u8],
    keys: &[String],
    post_quantum: Option<PostQuantumRule>,
) -> Option<SignatureVerdict> {
    let (plain, verdict) =
        a.ks.decrypt_verified(&a.id, ciphertext, keys, MailScope::Storage, post_quantum)
            .expect("decrypt");
    assert_eq!(plain, b"Subject: hi\r\n\r\nbody");
    verdict
}

#[test]
fn a_signature_by_the_sender_key_is_valid() {
    let a = account();
    let verdict = open(
        &a,
        &sealed(&a, true),
        std::slice::from_ref(&a.key.public_key_armored),
    )
    .unwrap();
    assert_eq!(verdict.state, "valid");
    assert_eq!(
        verdict.key_fingerprint_hex.as_deref(),
        Some(a.key.fingerprint_hex.to_lowercase().as_str())
    );
    assert!(verdict.signed_at_millis.is_some_and(|t| t > 0));
    assert!(verdict.issuer_fingerprint_hex.is_none());
}

#[test]
fn a_signature_by_another_key_names_its_issuer() {
    let a = account();
    let other = generate(&Pass::generate(), "ines@thelemail.test");
    let verdict = open(&a, &sealed(&a, true), &[other.public_key_armored]).unwrap();
    assert_eq!(verdict.state, "unknown_key");
    assert!(verdict.key_fingerprint_hex.is_none());
    let issuer = verdict
        .issuer_fingerprint_hex
        .or(verdict.issuer_key_id_hex)
        .expect("issuer");
    assert!(a.key.fingerprint_hex.to_lowercase().contains(&issuer));
}

#[test]
fn an_unsigned_message_has_no_signature_and_no_keys_mean_no_verdict() {
    let a = account();
    let plain = sealed(&a, false);
    let verdict = open(&a, &plain, std::slice::from_ref(&a.key.public_key_armored)).unwrap();
    assert_eq!(verdict.state, "none");
    assert!(open(&a, &sealed(&a, true), &[]).is_none());
}

#[test]
fn a_classical_signature_after_the_sender_switched_is_missing_its_pair() {
    let a = account();
    let keys = std::slice::from_ref(&a.key.public_key_armored);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let rule = |since_ms: i64, received_at_ms: i64| {
        Some(PostQuantumRule {
            since_ms,
            received_at_ms,
        })
    };
    let after = open_since(&a, &sealed(&a, true), keys, rule(now - 3_600_000, now)).unwrap();
    assert_eq!(after.state, "invalid");
    assert_eq!(after.reason.as_deref(), Some("pq_signature_missing"));
    assert!(!after.post_quantum);

    let before = open_since(&a, &sealed(&a, true), keys, rule(now + 3_600_000, now)).unwrap();
    assert_eq!(before.state, "valid");
    assert!(!before.post_quantum);
}

#[test]
fn a_classical_signature_dated_before_the_switch_but_received_after_it_is_missing_its_pair() {
    let a = account();
    let keys = std::slice::from_ref(&a.key.public_key_armored);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let rule = PostQuantumRule {
        since_ms: now + 3_600_000,
        received_at_ms: now + 7_200_000,
    };
    let late = open_since(&a, &sealed(&a, true), keys, Some(rule)).unwrap();
    assert_eq!(late.state, "invalid");
    assert_eq!(late.reason.as_deref(), Some("pq_signature_missing"));
}
