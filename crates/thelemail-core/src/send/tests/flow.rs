use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thelemail_keystore::GetPublicKeyResponse;
use thelemail_mime::Party;
use thelemail_trust::Family;

use crate::CoreEvent;
use crate::directory::tests::{first_sight, log, rig, unlock, with_proof};
use crate::send::dispatch::{DispatchOptions, dispatch_send};
use crate::send::internal::{ComposeInput, SendingAccount};
use crate::send::keys::armored_fingerprint;
use crate::send::{RecipientClass, SendError, classify_address};
use crate::stub::{error, json as reply};

const RECIPIENT_ACCOUNT: &str = "4b1f2c3d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";

pub(super) fn decode(v: &Value) -> Vec<u8> {
    STANDARD.decode(v.as_str().expect("b64")).expect("b64")
}

pub(super) fn header<'a>(mime: &'a str, name: &str) -> Option<&'a str> {
    let head = mime.split("\r\n\r\n").next()?;
    head.split("\r\n")
        .find_map(|l| l.strip_prefix(&format!("{name}: ")))
}

pub(crate) fn confirm(core: &crate::Core, account: &str) {
    let GetPublicKeyResponse::Ok { fingerprint, .. } = core.keystore().get_public_key(account)
    else {
        panic!("locked")
    };
    crate::keystore::remember_own_key(account, &hex::encode(fingerprint));
}

#[tokio::test]
async fn a_paused_policy_stops_the_send_before_any_request() {
    let (stub, core, account) =
        rig(|_, _| error("500 Internal Server Error", "internal_error")).await;
    unlock(&core, &account);
    core.policy().hold(crate::policy::Standing::NeedsReset);
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![Party::new("", "nora@thelemail.test")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &DispatchOptions::default()).await,
        Err(SendError::PolicyPaused)
    );
    assert_eq!(stub.hits("/v1/accounts/lookup"), 0);
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn an_unconfirmed_own_key_stops_the_send_before_anything_is_sealed() {
    let (lookup, _) = first_sight();
    let body = lookup.to_string();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => reply("200 OK", &body),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![Party::new("", "nora@thelemail.test")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &DispatchOptions::default()).await,
        Err(SendError::AccountKeyUnverified)
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn an_announced_post_quantum_key_the_device_cannot_load_stops_the_send() {
    let (lookup, _) = first_sight();
    let body = lookup.to_string();
    let me = json!({
        "accountId": "a", "email": "ada@thelemail.test", "fullName": "Ada",
        "status": "active", "createdAt": "2026-01-01T00:00:00Z",
        "keyFingerprint": "ab", "keyVersion": 2,
        "pqKeyFingerprint": "cd".repeat(32), "mailWriteProfile": "mail-pq-v1"
    })
    .to_string();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/me" => reply("200 OK", &me),
        "/v1/accounts/lookup" => reply("200 OK", &body),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![Party::new("", "nora@thelemail.test")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &DispatchOptions::default()).await,
        Err(SendError::AccountKeyUnverified)
    );
    assert_eq!(stub.hits("/v1/me/keys"), 1);
    assert_eq!(stub.hits("/v1/messages"), 0);
}

#[tokio::test]
async fn an_internal_send_seals_every_copy_and_posts_one_request() {
    let (lookup, address) = first_sight();
    let logged = log(&lookup, &address);
    let lookup_body = with_proof(&lookup, &logged).to_string();
    let recipient_key = lookup["publicKeyArmored"].as_str().unwrap().to_owned();
    let (stub, core, account) = rig(move |seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => reply("200 OK", &lookup_body),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/messages" => reply(
            "200 OK",
            r#"{"messageId":"m-1","storedAt":"2026-12-01T09:00:00Z"}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    logged.serve(&stub, &core);
    unlock(&core, &account);
    confirm(&core, &account);
    let mut events = core.subscribe();

    let (local, domain) = address.split_once('@').unwrap();
    let tagged = format!("{local}+lists@{domain}");
    let input = ComposeInput {
        to: vec![Party::new("", &address)],
        bcc: vec![Party::new("Tagged", &tagged)],
        subject: "Lunch on Friday".into(),
        body: "Hi Nora,\nlunch?".into(),
        body_html: Some("<p>Hi Nora,</p><p>lunch?</p>".into()),
        in_reply_to_message_id: Some("seed-1".into()),
        in_reply_to_header: Some("<parent@thelemail.test>".into()),
        references: vec![
            "<root@thelemail.test>".into(),
            "<parent@thelemail.test>".into(),
        ],
        ..ComposeInput::default()
    };
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: Some("Ada Calloway".into()),
    };
    let sent = dispatch_send(&core, &sending, &input, &DispatchOptions::default())
        .await
        .expect("send");
    assert_eq!(sent.message_id, "m-1");

    let posted = stub
        .requests()
        .into_iter()
        .find(|r| r.method == "POST" && r.path == "/v1/messages")
        .expect("send request");
    let req: Value = serde_json::from_str(&posted.body).expect("json");
    assert_eq!(req["source"], "internal");
    assert_eq!(req["schemaVersion"], 1);
    assert_eq!(req["from"], "ada@thelemail.test");
    assert_eq!(req["inReplyToMessageId"], "seed-1");
    assert_eq!(req["inReplyToHeader"], "<parent@thelemail.test>");
    assert_eq!(req["references"].as_array().unwrap().len(), 2);
    assert!(req.get("forwardCopies").is_none());
    let external_id = req["externalMessageId"].as_str().unwrap().to_owned();
    assert!(external_id.starts_with('<') && external_id.ends_with("@thelemail.test>"));

    let recipients = req["recipients"].as_array().unwrap();
    assert_eq!(recipients.len(), 1);
    assert_eq!(recipients[0]["accountId"], RECIPIENT_ACCOUNT);
    assert_eq!(recipients[0]["address"], address.as_str());

    let sent_env = &req["sent"];
    let body_cipher = decode(&sent_env["encryptedBody"]);
    assert_eq!(
        sent_env["bodySha256"],
        STANDARD.encode(Sha256::digest(&body_cipher))
    );
    assert_eq!(sent_env["bodySizeBytes"], body_cipher.len());
    let mime = core
        .keystore()
        .decrypt_bytes(&account, &body_cipher, None)
        .expect("sender copy opens");
    let mime = String::from_utf8(mime).unwrap();
    assert_eq!(header(&mime, "Message-ID"), Some(external_id.as_str()));
    assert_eq!(
        header(&mime, "From"),
        Some("\"Ada Calloway\" <ada@thelemail.test>")
    );
    assert_eq!(
        header(&mime, "To"),
        Some(format!("\"Nora Calloway\" <{address}>").as_str())
    );
    assert_eq!(
        header(&mime, "Bcc"),
        Some(format!("\"Nora Calloway\" <{tagged}>").as_str())
    );
    assert_eq!(
        header(&mime, "In-Reply-To"),
        Some("<parent@thelemail.test>")
    );
    assert!(mime.contains("multipart/alternative"));

    let preview = core
        .keystore()
        .decrypt_bytes(&account, &decode(&sent_env["encryptedPreview"]), None)
        .expect("sender preview opens");
    let preview: Value = serde_json::from_slice(&preview).unwrap();
    assert_eq!(preview["subject"], "Lunch on Friday");
    assert_eq!(preview["sender"]["display"], "Ada Calloway");
    let kinds: Vec<&str> = preview["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["to", "bcc"]);
    assert!(preview.get("delivered_to").is_none());

    let envelope = &recipients[0]["envelope"];
    let recipient_fp = armored_fingerprint(&recipient_key).unwrap();
    assert_eq!(envelope["bodyKeyFingerprint"], recipient_fp.as_str());
    assert_eq!(envelope["previewKeyFingerprint"], recipient_fp.as_str());
    let keys: Value = thelemail_trust::call(
        Family::Testkit,
        &json!({"op": "subkeyFingerprints", "message": recipient_key}),
    )
    .expect("subkeys");
    let fingerprints: Vec<String> = serde_json::from_value(keys["fingerprints"].clone()).unwrap();
    for field in ["encryptedBody", "encryptedPreview"] {
        let packets: Value = thelemail_trust::call(
            Family::Testkit,
            &json!({"op": "packets", "message": envelope[field]}),
        )
        .expect("packets");
        let ids: Vec<String> = serde_json::from_value(packets["recipients"].clone()).unwrap();
        assert!(
            !ids.is_empty()
                && ids
                    .iter()
                    .all(|id| fingerprints.iter().any(|fp| fp.ends_with(id.as_str()))),
            "{field} is not sealed to the directory key: {packets}"
        );
    }
    assert!(
        core.keystore()
            .decrypt_bytes(&account, &decode(&envelope["encryptedBody"]), None)
            .is_err()
    );

    let mut changed = false;
    while let Ok(event) = events.try_recv() {
        changed |=
            matches!(event, CoreEvent::MailboxChanged { account_id } if account_id == account);
    }
    assert!(changed);
}

#[tokio::test]
async fn a_stale_generation_reloads_keys_and_seals_the_send_again() {
    let (lookup, address) = first_sight();
    let logged = log(&lookup, &address);
    let lookup_body = with_proof(&lookup, &logged).to_string();
    let keys_body = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let served = keys_body.clone();
    let (stub, core, account) = rig(move |seen, hits| match seen.path.as_str() {
        "/v1/accounts/lookup" => reply("200 OK", &lookup_body),
        "/v1/me/signatures" => reply("200 OK", r#"{"signatures":[]}"#),
        "/v1/me/keys" => reply("200 OK", &served.lock().unwrap()),
        "/v1/messages" if hits == 1 => error("409 Conflict", "crypto_generation_stale"),
        "/v1/messages" => reply(
            "200 OK",
            r#"{"messageId":"m-2","storedAt":"2026-12-01T09:00:00Z"}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    logged.serve(&stub, &core);
    let key = unlock(&core, &account);
    confirm(&core, &account);
    *keys_body.lock().unwrap() = json!({
        "currentVersion": 1,
        "keys": [{
            "scope": "external",
            "keyVersion": 1,
            "keyFingerprint": key["fingerprint"],
            "publicKeyArmored": key["publicKey"],
            "encryptedPrivateKey": key["encryptedPrivateKey"],
            "privateState": "available",
            "isCurrent": true
        }]
    })
    .to_string();

    let input = ComposeInput {
        to: vec![Party::new("", &address)],
        subject: "Stale".into(),
        body: "again".into(),
        ..ComposeInput::default()
    };
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let sent = dispatch_send(&core, &sending, &input, &DispatchOptions::default())
        .await
        .expect("send after reload");
    assert_eq!(sent.message_id, "m-2");
    assert_eq!(stub.hits("/v1/me/keys"), 1);

    let posts: Vec<Value> = stub
        .requests()
        .into_iter()
        .filter(|r| r.method == "POST" && r.path == "/v1/messages")
        .map(|r| serde_json::from_str(&r.body).expect("json"))
        .collect();
    assert_eq!(posts.len(), 2);
    let body = |p: &Value| p["recipients"][0]["envelope"]["encryptedBody"].clone();
    assert_ne!(body(&posts[0]), body(&posts[1]));
    assert_ne!(
        posts[0]["sent"]["encryptedBody"],
        posts[1]["sent"]["encryptedBody"]
    );
    core.keystore()
        .decrypt_bytes(&account, &decode(&posts[1]["sent"]["encryptedBody"]), None)
        .expect("resealed copy opens");
}

#[tokio::test]
async fn a_missing_account_is_external_and_an_internal_approval_is_a_downgrade() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    assert_eq!(
        classify_address(&core, &account, "Someone@Example.org").await,
        Ok(RecipientClass::External)
    );
    assert_eq!(
        classify_address(&core, &account, " someone@example.org").await,
        Ok(RecipientClass::External)
    );
    assert_eq!(stub.hits("/v1/accounts/lookup"), 1);
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![Party::new("", "someone@example.org")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    let approved = DispatchOptions {
        approved: Some(HashMap::from([(
            "someone@example.org".to_owned(),
            crate::trust::enc::Approved::Internal,
        )])),
        ..DispatchOptions::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &approved).await,
        Err(SendError::EncryptionDowngrade {
            address: "someone@example.org".into()
        })
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
    assert_eq!(stub.hits("/v1/external-keys/lookup"), 0);
}

#[tokio::test]
async fn a_platform_address_without_an_account_is_refused_before_anything_is_sent() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    assert_eq!(
        classify_address(&core, &account, "Nobody@Temail.org").await,
        Err(SendError::RecipientUnknown {
            address: "nobody@temail.org".into()
        })
    );
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![
            Party::new("", "someone@example.org"),
            Party::new("", "nobody@thelemail.com"),
        ],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    let approved = DispatchOptions {
        approved: Some(HashMap::from([
            (
                "someone@example.org".to_owned(),
                crate::trust::enc::Approved::Cleartext,
            ),
            (
                "nobody@thelemail.com".to_owned(),
                crate::trust::enc::Approved::Cleartext,
            ),
        ])),
        ..DispatchOptions::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &approved).await,
        Err(SendError::RecipientUnknown {
            address: "nobody@thelemail.com".into()
        })
    );
    assert_eq!(stub.hits("/v1/messages"), 0);
    assert_eq!(stub.hits("/v1/external-keys/lookup"), 0);
    assert_eq!(
        classify_address(&core, &account, "nobody@temail.org").await,
        Err(SendError::RecipientUnknown {
            address: "nobody@temail.org".into()
        })
    );
    assert_eq!(stub.hits("/v1/accounts/lookup"), 4);
}

#[tokio::test]
async fn an_address_with_a_directory_pin_is_never_sent_in_the_clear() {
    let (stub, core, account) = rig(|seen, _| match seen.path.as_str() {
        "/v1/accounts/lookup" => error("404 Not Found", "not_found"),
        _ => error("500 Internal Server Error", "internal_error"),
    })
    .await;
    unlock(&core, &account);
    core.mirror()
        .with_conn(&account, |c| {
            thelemail_store::directory::upsert_seen(
                c,
                thelemail_store::directory::Pins::Contacts,
                &thelemail_store::directory::SeenRecord {
                    address: "nora@thelemail.test".into(),
                    version: 3,
                    key_fingerprint: "ab".repeat(32),
                    account_id: Some("acct-nora".into()),
                    first_seen_at: 1,
                    last_seen_at: 1,
                    pq_key_fingerprint: None,
                    identity: None,
                },
            )
            .map_err(|e| e.to_string())
        })
        .unwrap();
    let sending = SendingAccount {
        account_id: account.clone(),
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let input = ComposeInput {
        to: vec![Party::new("", "nora@thelemail.test")],
        subject: "x".into(),
        ..ComposeInput::default()
    };
    let approved = DispatchOptions {
        approved: Some(HashMap::from([(
            "nora@thelemail.test".to_owned(),
            crate::trust::enc::Approved::Cleartext,
        )])),
        ..DispatchOptions::default()
    };
    assert_eq!(
        dispatch_send(&core, &sending, &input, &approved).await,
        Err(SendError::EncryptionDowngrade {
            address: "nora@thelemail.test".into()
        })
    );
    assert_eq!(stub.hits("/v1/submission/intents"), 0);
    assert_eq!(stub.hits("/v1/external-keys/lookup"), 0);
}

#[tokio::test]
async fn nobody_to_send_to_is_refused_before_any_request() {
    let (stub, core, account) = rig(|_, _| error("500 Internal Server Error", "x")).await;
    let sending = SendingAccount {
        account_id: account,
        email: "ada@thelemail.test".into(),
        full_name: None,
    };
    let out = dispatch_send(
        &core,
        &sending,
        &ComposeInput::default(),
        &DispatchOptions::default(),
    )
    .await;
    assert_eq!(out, Err(SendError::NoRecipients));
    assert!(stub.requests().is_empty());
}
