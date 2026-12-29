use std::sync::Mutex;

use serde_json::json;

use super::*;
use crate::signin::tests::{fixture, signed_in};
use crate::stub::{ACCOUNT, json as reply, no_content};

fn sealed(core: &Core, address: &str) -> String {
    let ks = core.keystore();
    let GetPublicKeyResponse::Ok {
        public_key_armored, ..
    } = ks.get_internal_public_key(ACCOUNT)
    else {
        panic!("no public key");
    };
    let EncryptResponse::Ok { ciphertext, .. } = ks.encrypt(EncryptArgs {
        account_id: ACCOUNT.to_owned(),
        recipient_public_key_armored: public_key_armored,
        plaintext: address.as_bytes().to_vec(),
        sign_with_vault_key: true,
        alias_id: None,
    }) else {
        panic!("encrypt failed");
    };
    STANDARD.encode(ciphertext)
}

#[test]
fn only_full_addresses_can_be_blocked() {
    for ok in ["a@b.co", "ada.l@mail.example.org", "x+y@sub.d.io"] {
        assert!(is_full_address(ok), "{ok}");
    }
    for bad in [
        "",
        "example.com",
        "@example.com",
        "ada@",
        "ada@example",
        "ada@.com",
        "ada@example.",
        "a@b@c.com",
        "ada @example.com",
    ] {
        assert!(!is_full_address(bad), "{bad}");
    }
}

#[tokio::test]
async fn the_list_opens_each_sealed_address_and_keeps_the_rest_encrypted() {
    let label: std::sync::Arc<Mutex<String>> = Default::default();
    let answer = label.clone();
    let f = fixture(move |seen, _, _| {
        (seen.path == "/v1/blocked-senders" && seen.method == "GET").then(|| {
            let body = json!({"blockedSenders": [
                {"id": "b1", "createdAt": "2026-12-01T10:00:00Z", "sealedLabel": *answer.lock().unwrap()},
                {"id": "b2", "createdAt": "2026-12-02T10:00:00Z", "sealedLabel": "bm90IGEgbWVzc2FnZQ=="},
                {"id": "b3", "createdAt": "2026-12-03T10:00:00Z"}
            ]});
            reply("200 OK", &body.to_string())
        })
    })
    .await;
    signed_in(&f).await;
    *label.lock().unwrap() = sealed(&f.core, "  spam@example.com \n");
    let entries = blocked(&f.core, ACCOUNT).await.expect("list");
    assert_eq!(
        entries,
        vec![
            BlockedEntry {
                id: "b1".into(),
                created_at: "2026-12-01T10:00:00Z".into(),
                address: Some("spam@example.com".into()),
            },
            BlockedEntry {
                id: "b2".into(),
                created_at: "2026-12-02T10:00:00Z".into(),
                address: None,
            },
            BlockedEntry {
                id: "b3".into(),
                created_at: "2026-12-03T10:00:00Z".into(),
                address: None,
            },
        ]
    );
}

#[tokio::test]
async fn unblocking_deletes_the_entry_by_id() {
    let f = fixture(|seen, _, _| {
        (seen.method == "DELETE" && seen.path.starts_with("/v1/blocked-senders/")).then(no_content)
    })
    .await;
    signed_in(&f).await;
    unblock(&f.core, ACCOUNT, "b/1").await.expect("unblocked");
    let seen = f
        .stub
        .requests()
        .into_iter()
        .find(|s| s.method == "DELETE")
        .expect("delete sent");
    assert_eq!(seen.path, "/v1/blocked-senders/b%2F1");
}

#[tokio::test]
async fn only_entries_under_an_old_key_are_sent_back() {
    let label: std::sync::Arc<Mutex<String>> = Default::default();
    let answer = label.clone();
    let f = fixture(move |seen, _, _| {
        if seen.method == "PUT" && seen.path.starts_with("/v1/blocked-senders/") {
            return Some(no_content());
        }
        (seen.path == "/v1/blocked-senders" && seen.method == "GET").then(|| {
            let sealed = answer.lock().unwrap().clone();
            let body = json!({"blockedSenders": [
                {"id": "old", "createdAt": "", "sealedLabel": sealed, "needsReindex": true},
                {"id": "current", "createdAt": "", "sealedLabel": sealed, "needsReindex": false},
                {"id": "unreadable", "createdAt": "", "sealedLabel": "bm90IGEgbWVzc2FnZQ==", "needsReindex": true},
                {"id": "bare", "createdAt": "", "needsReindex": true}
            ]});
            reply("200 OK", &body.to_string())
        })
    })
    .await;
    signed_in(&f).await;
    *label.lock().unwrap() = sealed(&f.core, "spam@example.com");
    reindex_blocked(f.core.clone(), ACCOUNT.to_owned()).await;
    let sent: Vec<_> = f
        .stub
        .requests()
        .into_iter()
        .filter(|s| s.method == "PUT" && s.path.starts_with("/v1/blocked-senders/"))
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path, "/v1/blocked-senders/old/address");
}
