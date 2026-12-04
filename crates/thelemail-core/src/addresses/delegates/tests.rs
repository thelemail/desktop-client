use serde_json::{Value, json};

use super::*;

fn fixture() -> Value {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/addresses/delegates.json"
    ))
    .expect("delegates fixture");
    serde_json::from_str(&raw).expect("delegates json")
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

#[test]
fn the_authorization_is_byte_for_byte_the_web_canonical_form() {
    for case in fixture()["authorizations"].as_array().unwrap() {
        let input = &case["input"];
        let mode = match text(input, "permission") {
            "forward-plaintext" => ForwardingMode::Plain,
            _ => ForwardingMode::Encrypted,
        };
        let bytes = canonical_authorization(&Authorization {
            account_id: text(input, "accountId"),
            address: text(input, "address"),
            destination: text(input, "destination"),
            encryption_key_fingerprint: text(input, "encryptionKeyFingerprint"),
            issued_at: text(input, "issuedAt"),
            signer_key_fingerprint: text(input, "signerKeyFingerprint"),
            mode,
        });
        assert_eq!(String::from_utf8(bytes).unwrap(), text(case, "canonical"));
    }
}

#[test]
fn the_issue_time_drops_milliseconds_like_the_web() {
    for case in fixture()["timestamps"].as_array().unwrap() {
        assert_eq!(
            authorization_timestamp(case["millis"].as_i64().unwrap()),
            text(case, "text")
        );
    }
}

#[test]
fn delegation_status_matches_the_web() {
    for case in fixture()["statuses"].as_array().unwrap() {
        let status = delegation_status(
            case["revokedAt"].as_str(),
            text(case, "notAfter"),
            case["now"].as_i64().unwrap(),
        );
        assert_eq!(status.as_str(), text(case, "status"), "{case}");
    }
}

#[test]
fn delivery_labels_and_tones_match_the_web() {
    for case in fixture()["labels"].as_array().unwrap() {
        let status = text(case, "status");
        assert_eq!(delivery_label(status), text(case, "label"), "{status}");
        assert_eq!(
            delivery_tone(status).as_str(),
            text(case, "tone"),
            "{status}"
        );
    }
}

#[test]
fn delivery_summaries_match_the_web() {
    for case in fixture()["summaries"].as_array().unwrap() {
        let recent: Vec<ForwardDelivery> = serde_json::from_value(case["recent"].clone()).unwrap();
        let delegation = ReadDelegation { recent, ..blank() };
        let got = summarise(&delegation);
        let want = &case["summary"];
        assert_eq!(
            json!({
                "delivered": got.delivered,
                "skipped": got.skipped,
                "failed": got.failed,
                "latest": got.latest.map(|l| l.id),
            }),
            json!({
                "delivered": want["delivered"],
                "skipped": want["skipped"],
                "failed": want["failed"],
                "latest": want["latest"]["id"],
            })
        );
    }
}

#[test]
fn only_live_encrypted_classical_keys_are_flagged_once_post_quantum_is_confirmed() {
    let encrypted = ReadDelegation {
        key_algorithm: Some("openpgp-ed25519-x25519-v6".into()),
        ..blank()
    };
    assert!(classical_copy(true, &encrypted));
    assert!(!classical_copy(false, &encrypted));
    let pq = ReadDelegation {
        key_algorithm: Some(PQ_KEY_ALGORITHM.into()),
        ..blank()
    };
    assert!(!classical_copy(true, &pq));
    let plain = ReadDelegation {
        mode: ForwardingMode::Plain,
        ..blank()
    };
    assert!(!classical_copy(true, &plain));
    let revoked = ReadDelegation {
        state: ForwardingState::Revoked,
        ..encrypted
    };
    assert!(!classical_copy(true, &revoked));
}

fn blank() -> ReadDelegation {
    ReadDelegation {
        id: "rd".into(),
        address_id: String::new(),
        address: String::new(),
        label: String::new(),
        destination: String::new(),
        mode: ForwardingMode::Encrypted,
        state: ForwardingState::Active,
        encryption_key_fingerprint: None,
        key_algorithm: None,
        public_key_armored: None,
        not_before: String::new(),
        destination_verified_at: None,
        paused_at: None,
        revoked_at: None,
        replaces_id: None,
        created_at: String::new(),
        recent: Vec::new(),
    }
}
