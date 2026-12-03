use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use thelemail_mime::Party;
use thelemail_trust::Family;

use super::flow::{confirm, decode, header};
use crate::directory::tests::{bundle, first_sight, log, rig, unlock, with_proof};
use crate::send::dispatch::{DispatchOptions, dispatch_send};
use crate::send::external::{KeyedRecipient, encryption_groups, recipient_party};
use crate::send::internal::{ComposeInput, SendingAccount};
use crate::send::{EncryptStage, SendError};
use crate::stub::{Seen, error, json as reply};
use crate::trust::RecipientBlock;
use crate::trust::enc::Approved;

const UPLOAD: &str = "/v1/submission/intents/i-1/message";

fn key(name: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/send/keys")
            .join(name),
    )
    .expect("key fixture")
}

fn pinned(address: &str, armored: &str) -> String {
    reply(
        "200 OK",
        &json!({
            "address": address,
            "fingerprint": "q83vASNFZ4mrze8BI0VniavN7wE=",
            "algorithm": "ed25519",
            "armoredKey": armored,
            "source": "wkd",
            "status": "pinned",
            "firstSeenAt": "2026-10-01T09:00:00Z"
        })
        .to_string(),
    )
}

fn accepted(id: &str) -> String {
    reply(
        "200 OK",
        &json!({"messageId": id, "enqueuedAt": "2026-12-01T09:05:10Z"}).to_string(),
    )
}

fn intent(to: &[&str]) -> String {
    reply(
        "200 OK",
        &json!({
            "intentId": "i-1",
            "uploadUrl": UPLOAD,
            "messageId": "m-9",
            "messageIdHeader": "<srv-9@thelemail.test>",
            "date": "Tue, 01 Dec 2026 09:05:09 +0000",
            "from": {"name": "Ada Calloway", "address": "ada@thelemail.test"},
            "to": to.iter().map(|a| json!({"address": a})).collect::<Vec<_>>(),
            "expiresAt": "2026-12-01T09:20:09Z",
            "maxMessageBytes": 1_000_000,
            "recipients": to.iter().map(|a| json!({"address": a, "status": "downgraded"})).collect::<Vec<_>>()
        })
        .to_string(),
    )
}

fn sending(account: &str) -> SendingAccount {
    SendingAccount {
        account_id: account.to_owned(),
        email: "ada@thelemail.test".into(),
        full_name: Some("Ada Calloway".into()),
    }
}

fn lookup_of(seen: &Seen) -> String {
    serde_json::from_str::<Value>(&seen.body).unwrap()["email"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn posts(stub: &crate::stub::Stub) -> Vec<Value> {
    stub.requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path == "/v1/messages")
        .map(|r| serde_json::from_str(&r.body).unwrap())
        .collect()
}

fn packet_recipients(message: &str) -> Vec<String> {
    let packets: Value = thelemail_trust::call(
        Family::Testkit,
        &json!({"op": "packets", "message": message}),
    )
    .expect("packets");
    serde_json::from_value(packets["recipients"].clone()).unwrap()
}

#[test]
fn visible_recipients_share_one_copy_and_each_blind_one_gets_its_own() {
    let k = |a: &str| KeyedRecipient {
        address: a.into(),
        display: String::new(),
        armored_key: format!("key-{a}"),
        fingerprint: String::new(),
    };
    let keyed = [
        k("a@x.org"),
        k("B@x.org"),
        k("c@x.org"),
        k("a@x.org"),
        k("d@x.org"),
    ];
    let visible = [Party::new("", "A@x.org "), Party::new("", "b@x.org")];
    let groups = encryption_groups(&keyed, &visible);
    let addrs: Vec<Vec<&str>> = groups
        .iter()
        .map(|g| g.addresses.iter().map(String::as_str).collect())
        .collect();
    assert_eq!(
        addrs,
        [vec!["a@x.org", "B@x.org"], vec!["c@x.org"], vec!["d@x.org"]]
    );
    assert_eq!(groups[0].armored_keys, ["key-a@x.org", "key-B@x.org"]);

    let blind_only = encryption_groups(&keyed[2..3], &visible);
    assert_eq!(blind_only.len(), 1);
    assert_eq!(blind_only[0].addresses, ["c@x.org"]);
}

#[test]
fn a_display_name_is_trimmed_capped_and_dropped_when_it_repeats_the_address() {
    assert_eq!(
        recipient_party(&Party::new("  Bo  ", "bo@x.org"))
            .name
            .as_deref(),
        Some("Bo")
    );
    assert_eq!(
        recipient_party(&Party::new("BO@X.org", "bo@x.org")).name,
        None
    );
    assert_eq!(recipient_party(&Party::new("   ", "bo@x.org")).name, None);
    let long = "é".repeat(300);
    assert_eq!(
        recipient_party(&Party::new(long, "bo@x.org"))
            .name
            .unwrap()
            .chars()
            .count(),
        255
    );
    let emoji = format!("{}{}", "a".repeat(254), "😀");
    assert_eq!(
        recipient_party(&Party::new(emoji, "bo@x.org"))
            .name
            .unwrap(),
        "a".repeat(254)
    );
}

#[tokio::test]
async fn a_wkd_recipient_gets_an_encrypted_copy_and_the_sender_keeps_a_sealed_one() {
    let v6 = key("v6.asc");
    let armored = v6.clone();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => pinned(&lookup_of(seen), &armored),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/messages" => accepted("m-7"),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let input = ComposeInput {
        to: vec![Party::new("Bo Example", "bo@example.org")],
        bcc: vec![Party::new("", "hidden@example.org")],
        subject: "Plans".into(),
        body: "Hello Bo".into(),
        ..ComposeInput::default()
    };
    let approved = DispatchOptions {
        approved: Some(HashMap::from([
            ("bo@example.org".to_owned(), Approved::Encrypted),
            ("hidden@example.org".to_owned(), Approved::Encrypted),
        ])),
        ..DispatchOptions::default()
    };
    let sent = dispatch_send(&core, &sending(&account), &input, &approved)
        .await
        .expect("send");
    assert_eq!(sent.message_id, "m-7");
    assert_eq!(stub.hits(UPLOAD), 0);

    let reqs = posts(&stub);
    assert_eq!(reqs.len(), 1);
    let req = &reqs[0];
    assert!(req.get("source").is_none());
    assert_eq!(
        req["to"],
        json!([{"name": "Bo Example", "address": "bo@example.org"}])
    );
    assert_eq!(req["bcc"], json!([{"address": "hidden@example.org"}]));
    assert!(req.get("cc").is_none());
    assert!(req.get("from").is_none());
    assert!(req.get("sentMessageId").is_none());

    let copies = req["encryptedCopies"].as_array().unwrap();
    assert_eq!(copies.len(), 2);
    assert_eq!(copies[0]["addresses"], json!(["bo@example.org"]));
    assert_eq!(copies[1]["addresses"], json!(["hidden@example.org"]));
    for c in copies {
        let body = c["encryptedBody"].as_str().unwrap();
        assert!(body.starts_with("-----BEGIN PGP MESSAGE-----"));
        assert!(!packet_recipients(body).is_empty());
        assert!(
            core.keystore()
                .decrypt_bytes(&account, body.as_bytes(), None)
                .is_err()
        );
    }

    let sent_env = &req["sent"];
    let mime = core
        .keystore()
        .decrypt_bytes(&account, &decode(&sent_env["encryptedBody"]), None)
        .expect("sender copy opens");
    let mime = String::from_utf8(mime).unwrap();
    assert_eq!(header(&mime, "Bcc"), Some("hidden@example.org"));
    assert_eq!(header(&mime, "To"), Some("\"Bo Example\" <bo@example.org>"));
    let preview = core
        .keystore()
        .decrypt_bytes(&account, &decode(&sent_env["encryptedPreview"]), None)
        .expect("preview opens");
    let preview: Value = serde_json::from_slice(&preview).unwrap();
    assert_eq!(preview["subject"], "Plans");
}

#[tokio::test]
async fn a_recipient_without_a_key_is_delivered_in_the_clear_through_the_intent() {
    let uploaded = Arc::new(Mutex::new(String::new()));
    let store = uploaded.clone();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => error("404 Not Found", "not_found"),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/messages" => intent(&["bo@example.org"]),
        UPLOAD => {
            *store.lock().unwrap() = seen.body.clone();
            accepted("m-9")
        }
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let input = ComposeInput {
        to: vec![Party::new("", "bo@example.org")],
        bcc: vec![Party::new("", "bo@example.org")],
        subject: "Plain".into(),
        body: "No key here".into(),
        ..ComposeInput::default()
    };
    let approved = DispatchOptions {
        approved: Some(HashMap::from([(
            "bo@example.org".to_owned(),
            Approved::Cleartext,
        )])),
        ..DispatchOptions::default()
    };
    let sent = dispatch_send(&core, &sending(&account), &input, &approved)
        .await
        .expect("send");
    assert_eq!(sent.message_id, "m-9");
    assert_eq!(stub.hits("/v1/external-keys/lookup"), 1);

    let req = &posts(&stub)[0];
    assert!(req.get("encryptedCopies").is_none());
    assert!(req.get("sent").is_some());

    let mime = uploaded.lock().unwrap().clone();
    assert_eq!(header(&mime, "Message-ID"), Some("<srv-9@thelemail.test>"));
    assert_eq!(header(&mime, "To"), Some("bo@example.org"));
    assert_eq!(header(&mime, "Bcc"), None);
    assert!(mime.contains("No key here"));
    assert!(mime.split("\r\n").all(|l| l.len() <= 998 && l.is_ascii()));
}

#[tokio::test]
async fn an_unapproved_keyless_recipient_is_a_downgrade_and_nothing_is_sent() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => error("404 Not Found", "not_found"),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let input = ComposeInput {
        to: vec![Party::new("", "bo@example.org")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    for mode in [Some(Approved::Encrypted), None] {
        let opts = DispatchOptions {
            approved: Some(
                mode.map(|m| HashMap::from([("bo@example.org".to_owned(), m)]))
                    .unwrap_or_default(),
            ),
            ..DispatchOptions::default()
        };
        assert_eq!(
            dispatch_send(&core, &sending(&account), &input, &opts).await,
            Err(SendError::EncryptionDowngrade {
                address: "bo@example.org".into()
            })
        );
    }
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn a_changed_external_key_stops_the_send_with_the_pin_it_replaces() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => reply(
            "200 OK",
            &json!({
                "address": "bo@example.org",
                "fingerprint": "q83vASNFZ4mrze8BI0VniavN7wE=",
                "algorithm": "ed25519",
                "armoredKey": "-----BEGIN PGP PUBLIC KEY BLOCK-----",
                "source": "wkd",
                "status": "changed",
                "firstSeenAt": "2026-12-01T09:00:00Z",
                "previousFingerprint": "ASNFZ4mrze8BI0VniavN7wEjRWc=",
                "previousFirstSeenAt": "2026-03-04T10:00:00Z"
            })
            .to_string(),
        ),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let input = ComposeInput {
        to: vec![Party::new("", "bo@example.org")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    let err = dispatch_send(
        &core,
        &sending(&account),
        &input,
        &DispatchOptions::default(),
    )
    .await
    .unwrap_err();
    let SendError::ExternalKeyChange(block) = &err else {
        panic!("{err:?}")
    };
    let RecipientBlock::ExternalKeyChange(change) = block.as_ref() else {
        panic!("{block:?}")
    };
    assert_eq!(change.address, "bo@example.org");
    assert_eq!(
        change.current_fingerprint_b64,
        "q83vASNFZ4mrze8BI0VniavN7wE="
    );
    assert!(change.previous_fingerprint.is_some());
    assert_eq!(err.code(), "external_key_change");
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn a_key_without_the_modern_profile_is_refused_before_submission() {
    let v4 = key("v4-seipdv1.asc");
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => pinned(&lookup_of(seen), &v4),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        _ => accepted("m-1"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let input = ComposeInput {
        to: vec![Party::new("", "old@example.org")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(
            &core,
            &sending(&account),
            &input,
            &DispatchOptions::default()
        )
        .await,
        Err(SendError::EncryptionUnsupported {
            address: "old@example.org".into()
        })
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn an_unusable_published_key_is_refused_by_name() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => error("422 Unprocessable Entity", "external_key_unusable"),
        _ => accepted("m-1"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let input = ComposeInput {
        to: vec![Party::new("", "weak@example.org")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(
            &core,
            &sending(&account),
            &input,
            &DispatchOptions::default()
        )
        .await,
        Err(SendError::EncryptionUnsupported {
            address: "weak@example.org".into()
        })
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn an_attachment_still_uploading_stops_an_external_send() {
    let v6 = key("v6.asc");
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => pinned(&lookup_of(seen), &v6),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        _ => accepted("m-1"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let input = ComposeInput {
        to: vec![Party::new("", "bo@example.org")],
        subject: "x".into(),
        attachments: vec![crate::send::ComposeAttachment {
            filename: "a.txt".into(),
            content_type: "text/plain".into(),
            disposition: thelemail_mime::Disposition::Attachment,
            content_id: None,
            bytes: Arc::new(b"hi".to_vec()),
            sender_descriptor: None,
            recipient_descriptors: HashMap::new(),
        }],
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(
            &core,
            &sending(&account),
            &input,
            &DispatchOptions::default()
        )
        .await,
        Err(SendError::Encrypt(EncryptStage::AttachmentsUploading))
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
}

fn internal_rig_lookup() -> (String, String) {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    (
        with_proof(&lookup, &logged.bundles[0], None).to_string(),
        address,
    )
}

#[tokio::test]
async fn a_mixed_send_delivers_inside_first_and_links_the_outside_copy_to_it() {
    let (lookup_body, nora) = internal_rig_lookup();
    let internal = nora.clone();
    let v6 = key("v6.asc");
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" if seen.body.contains(&internal) => reply("200 OK", &lookup_body),
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => match lookup_of(seen).as_str() {
            "bo@example.org" => pinned("bo@example.org", &v6),
            _ => error("404 Not Found", "not_found"),
        },
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/messages" if seen.body.contains(r#""source":"internal""#) => reply(
            "200 OK",
            r#"{"messageId":"m-1","storedAt":"2026-12-01T09:00:00Z"}"#,
        ),
        "/v1/messages" => intent(&["cy@example.org"]),
        UPLOAD => accepted("m-2"),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let input = ComposeInput {
        to: vec![Party::new("", &nora), Party::new("Bo", "bo@example.org")],
        cc: vec![Party::new("", "cy@example.org")],
        subject: "Mixed".into(),
        body: "Hello all".into(),
        ..ComposeInput::default()
    };
    let opts = DispatchOptions {
        approved: Some(HashMap::from([
            (nora.clone(), Approved::Internal),
            ("bo@example.org".to_owned(), Approved::Encrypted),
            ("cy@example.org".to_owned(), Approved::Cleartext),
        ])),
        ..DispatchOptions::default()
    };
    let sent = dispatch_send(&core, &sending(&account), &input, &opts)
        .await
        .expect("send");
    assert_eq!(sent.message_id, "m-1");

    let order: Vec<String> = stub
        .requests()
        .into_iter()
        .filter(|r| r.path == "/v1/external-keys/lookup" || r.path == "/v1/messages")
        .map(|r| r.path)
        .collect();
    assert_eq!(
        order,
        [
            "/v1/external-keys/lookup",
            "/v1/external-keys/lookup",
            "/v1/messages",
            "/v1/messages"
        ]
    );

    let reqs = posts(&stub);
    let inside = &reqs[0];
    assert_eq!(inside["source"], "internal");
    let delivered: Vec<&str> = inside["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["address"].as_str().unwrap())
        .collect();
    assert_eq!(delivered, [nora.as_str()]);
    let mime = core
        .keystore()
        .decrypt_bytes(&account, &decode(&inside["sent"]["encryptedBody"]), None)
        .expect("sent copy");
    let mime = String::from_utf8(mime).unwrap();
    assert!(header(&mime, "To").unwrap().contains("bo@example.org"));
    assert_eq!(header(&mime, "Cc"), Some("cy@example.org"));

    let outside = &reqs[1];
    assert_eq!(outside["sentMessageId"], "m-1");
    assert!(outside.get("sent").is_none());
    assert_eq!(
        outside["to"],
        json!([{"name": "Bo", "address": "bo@example.org"}])
    );
    assert_eq!(outside["cc"], json!([{"address": "cy@example.org"}]));
    let copies = outside["encryptedCopies"].as_array().unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["addresses"], json!(["bo@example.org"]));
    assert_eq!(stub.hits(UPLOAD), 1);
}

#[tokio::test]
async fn retrying_a_mixed_send_after_the_outside_leg_failed_delivers_inside_once() {
    let (lookup_body, nora) = internal_rig_lookup();
    let internal = nora.clone();
    let v6 = key("v6.asc");
    let outside_failed = Arc::new(Mutex::new(false));
    let failed = outside_failed.clone();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" if seen.body.contains(&internal) => reply("200 OK", &lookup_body),
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => match lookup_of(seen).as_str() {
            "bo@example.org" => pinned("bo@example.org", &v6),
            _ => error("404 Not Found", "not_found"),
        },
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/messages" if seen.body.contains(r#""source":"internal""#) => reply(
            "200 OK",
            r#"{"messageId":"m-1","storedAt":"2026-12-01T09:00:00Z"}"#,
        ),
        "/v1/messages" if !std::mem::replace(&mut *failed.lock().unwrap(), true) => {
            error("400 Bad Request", "invalid_request")
        }
        "/v1/messages" => intent(&["cy@example.org"]),
        UPLOAD => accepted("m-2"),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let input = ComposeInput {
        to: vec![Party::new("", &nora), Party::new("Bo", "bo@example.org")],
        cc: vec![Party::new("", "cy@example.org")],
        subject: "Mixed".into(),
        body: "Hello all".into(),
        ..ComposeInput::default()
    };
    let opts = DispatchOptions {
        approved: Some(HashMap::from([
            (nora.clone(), Approved::Internal),
            ("bo@example.org".to_owned(), Approved::Encrypted),
            ("cy@example.org".to_owned(), Approved::Cleartext),
        ])),
        ..DispatchOptions::default()
    };
    let inside = |stub: &crate::stub::Stub| {
        posts(stub)
            .iter()
            .filter(|p| p["source"] == "internal")
            .count()
    };
    assert!(
        dispatch_send(&core, &sending(&account), &input, &opts)
            .await
            .is_err()
    );
    assert_eq!(inside(&stub), 1);

    let sent = dispatch_send(&core, &sending(&account), &input, &opts)
        .await
        .expect("retry");
    assert_eq!(sent.message_id, "m-1");
    assert_eq!(inside(&stub), 1);
    let last = posts(&stub).pop().unwrap();
    assert_eq!(last["sentMessageId"], "m-1");

    let edited = ComposeInput {
        body: "Hello again".into(),
        ..input.clone()
    };
    dispatch_send(&core, &sending(&account), &edited, &opts)
        .await
        .expect("edited send");
    assert_eq!(inside(&stub), 2);
}

#[tokio::test]
async fn a_mixed_send_is_not_scheduled_and_a_downgrade_stops_it_before_the_inside_leg() {
    let (lookup_body, nora) = internal_rig_lookup();
    let internal = nora.clone();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" if seen.body.contains(&internal) => reply("200 OK", &lookup_body),
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        "/v1/external-keys/lookup" => error("404 Not Found", "not_found"),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        _ => accepted("m-1"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    let mut input = ComposeInput {
        to: vec![Party::new("", &nora), Party::new("", "bo@example.org")],
        subject: "Mixed".into(),
        scheduled_at: Some("2026-12-24T09:00:00Z".into()),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(
            &core,
            &sending(&account),
            &input,
            &DispatchOptions::default()
        )
        .await,
        Err(SendError::ScheduleUnsupported)
    );
    assert_eq!(stub.hits("/v1/external-keys/lookup"), 0);

    input.scheduled_at = None;
    let opts = DispatchOptions {
        approved: Some(HashMap::from([
            (nora.clone(), Approved::Internal),
            ("bo@example.org".to_owned(), Approved::Encrypted),
        ])),
        ..DispatchOptions::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending(&account), &input, &opts).await,
        Err(SendError::EncryptionDowngrade {
            address: "bo@example.org".into()
        })
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
}
