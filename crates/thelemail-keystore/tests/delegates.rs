mod support;

use serde_json::{Value, json};
use support::*;
use thelemail_keystore::*;
use thelemail_trust::Family;

const ACCOUNT: &str = "6d2b1f0e-3c4a-4e1b-9f7d-2a8c5e6b4d10";

fn inspect(armored: &str) -> Value {
    thelemail_trust::call(Family::Keys, &json!({"op": "inspect", "armored": armored})).unwrap()
}

fn unlocked() -> Keystore {
    let raw = include_str!("../../../fixtures/keyhistory/introduced.json");
    let f: Value = serde_json::from_str(raw).unwrap();
    let text = |k: &str| f[k].as_str().unwrap().to_owned();
    let ks = Keystore::new();
    open_with_passphrase(
        &ks,
        ACCOUNT,
        &Pass(text("passphrase")),
        &Key {
            fingerprint_hex: text("fingerprint"),
            encrypted_private_key_armored: text("encryptedPrivateKey"),
            public_key_armored: text("publicKey"),
        },
        1,
    );
    ks
}

fn delegation(ks: &Keystore, email: &str) -> CreateSigningDelegationKeyResponse {
    ks.create_signing_delegation_key(
        CreateSigningDelegationKeyArgs {
            account_id: ACCOUNT.into(),
            email: email.into(),
            valid_for_days: 90,
        },
        0,
    )
}

#[test]
fn a_signing_delegation_key_signs_only_and_comes_with_its_retirement() {
    let ks = unlocked();
    let CreateSigningDelegationKeyResponse::Ok {
        key,
        revoked_public_key_armored,
        not_after,
    } = delegation(&ks, "Billing@Abbaye.test")
    else {
        panic!("no key");
    };
    let public = inspect(&key.public_key_armored);
    assert_eq!(public["fingerprint"], key.key_fingerprint_hex);
    assert_eq!(public["version"], 6);
    assert_eq!(public["encryptionCapable"], false);
    assert_eq!(public["emails"], json!(["billing@abbaye.test"]));
    let private = inspect(&key.private_key_armored);
    assert_eq!(private["private"], true);
    assert_eq!(private["fingerprint"], key.key_fingerprint_hex);
    assert_eq!(
        inspect(&revoked_public_key_armored)["fingerprint"],
        key.key_fingerprint_hex
    );
    assert_ne!(revoked_public_key_armored, key.public_key_armored);
    let expires: jiff::Timestamp = not_after.parse().unwrap();
    let hours = expires.duration_since(jiff::Timestamp::now()).as_hours();
    assert!((89 * 24..=90 * 24).contains(&hours), "{not_after}");
}

#[test]
fn a_forwarding_key_encrypts_to_one_subkey_without_expiry() {
    let ks = unlocked();
    let GenerateForwardingKeyResponse::Ok(key) = ks.generate_forwarding_key(
        GenerateForwardingKeyArgs {
            account_id: ACCOUNT.into(),
            email: "Support@Abbaye.test".into(),
        },
        0,
    ) else {
        panic!("no key");
    };
    let public = inspect(&key.public_key_armored);
    assert_eq!(public["fingerprint"], key.key_fingerprint_hex);
    assert_eq!(public["encryptionCapable"], true);
    assert_eq!(public["emails"], json!(["support@abbaye.test"]));
    assert_eq!(inspect(&key.private_key_armored)["private"], true);
}

#[test]
fn delegate_keys_need_an_unlocked_vault_and_an_address() {
    let locked = Keystore::new();
    assert_eq!(
        delegation(&locked, "billing@abbaye.test"),
        CreateSigningDelegationKeyResponse::Err("locked")
    );
    assert_eq!(
        locked.generate_forwarding_key(
            GenerateForwardingKeyArgs {
                account_id: ACCOUNT.into(),
                email: "support@abbaye.test".into(),
            },
            0,
        ),
        GenerateForwardingKeyResponse::Err("locked")
    );
    let ks = unlocked();
    assert_eq!(
        delegation(&ks, "billing"),
        CreateSigningDelegationKeyResponse::Err("invalid_address")
    );
    assert_eq!(
        ks.create_signing_delegation_key(
            CreateSigningDelegationKeyArgs {
                account_id: ACCOUNT.into(),
                email: "billing@abbaye.test".into(),
                valid_for_days: 731,
            },
            0,
        ),
        CreateSigningDelegationKeyResponse::Err("unknown")
    );
}
