use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use thelemail_keystore::attframe;
use thelemail_mime::Disposition;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::api::ApiError;
use crate::directory::tests::{bundle, first_sight, log, rig, unlock, with_proof};
use crate::send::keys::{armored_fingerprint, sha256_b64};
use crate::send::tests::flow::confirm;
use crate::stub::{Seen, Stub, error, json as reply};

const RECIPIENT_ACCOUNT: &str = "4b1f2c3d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
const SLOTS: &str = "/v1/attachments/upload-urls";
const LOOKUP: &str = "/v1/accounts/lookup";

fn recipient() -> (String, String, String) {
    let (lookup, address) = first_sight();
    let logged = log(
        &lookup,
        &address,
        false,
        json!([bundle(4)]),
        json!([]),
        json!([]),
    );
    let key = lookup["publicKeyArmored"].as_str().unwrap().to_owned();
    (
        with_proof(&lookup, &logged.bundles[0], None).to_string(),
        address,
        key,
    )
}

fn grants(seen: &Seen) -> String {
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    let slots: Vec<Value> = body["slots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let id = s["slotId"].as_str().unwrap();
            json!({
                "slotId": id,
                "objectKey": format!("obj-{id}"),
                "putPath": format!("/blob/{id}"),
                "expiresAt": "2026-12-02T12:00:00Z",
            })
        })
        .collect();
    reply("200 OK", &json!({ "slots": slots }).to_string())
}

fn looked_up(seen: &Seen) -> String {
    serde_json::from_str::<Value>(&seen.body).unwrap()["email"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn ready_rig(
    blob: impl Fn(usize) -> String + Send + Sync + 'static,
) -> (Stub, Arc<Core>, String, String, String) {
    let (lookup, address, key) = recipient();
    let known = address.clone();
    let (stub, core, account) = rig(move |seen, hits| match seen.path.as_str() {
        LOOKUP if looked_up(seen) == known => reply("200 OK", &lookup),
        LOOKUP => error("404 Not Found", "not_found"),
        SLOTS => grants(seen),
        p if p.starts_with("/blob/") => blob(hits),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    (stub, core, account, address, key)
}

fn source(len: usize) -> Source {
    Source {
        filename: "plan.pdf".into(),
        content_type: "application/pdf".into(),
        disposition: Disposition::Attachment,
        content_id: None,
        bytes: Arc::new((0..len).map(|i| (i * 31 % 251) as u8).collect()),
    }
}

fn quick() -> Policy {
    Policy {
        auto_retries: 1,
        retry_delay: Duration::from_millis(5),
    }
}

fn recorder() -> (Arc<Mutex<Vec<Update>>>, impl Fn(Update) + Send + Sync) {
    let seen: Arc<Mutex<Vec<Update>>> = Arc::default();
    let log = seen.clone();
    (seen, move |u| log.lock().unwrap().push(u))
}

fn blobs(stub: &Stub) -> Vec<Seen> {
    stub.requests()
        .into_iter()
        .filter(|r| r.path.starts_with("/blob/"))
        .collect()
}

fn slot_requests(stub: &Stub) -> Vec<Value> {
    stub.requests()
        .into_iter()
        .filter(|r| r.path == SLOTS)
        .map(|r| serde_json::from_str::<Value>(&r.body).unwrap()["slots"].clone())
        .collect()
}

#[tokio::test]
async fn a_file_is_sealed_for_the_sender_and_each_inside_account_then_streamed_up() {
    let (stub, core, account, address, key) = ready_rig(|_| reply("200 OK", "{}")).await;
    let file = source(2 * 1024 * 1024 + 4096);
    let (updates, report) = recorder();
    let outcome = upload(
        &core,
        &account,
        &file,
        &[address.clone(), "ghost@thelemail.test".into()],
        3,
        quick(),
        &CancellationToken::new(),
        &report,
    )
    .await;

    let Outcome::Ready(copies) = outcome else {
        panic!("{outcome:?}")
    };
    let slots = slot_requests(&stub);
    assert_eq!(slots.len(), 1);
    let slots = slots[0].as_array().unwrap();
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0]["role"], "sender");
    assert!(slots[0].get("recipientAccountId").is_none());
    assert_eq!(slots[1]["role"], "recipient");
    assert_eq!(slots[1]["recipientAccountId"], RECIPIENT_ACCOUNT);
    assert!(slots.iter().all(|s| s["ordinal"] == 3));
    assert_eq!(
        slots[1]["keyFingerprint"],
        armored_fingerprint(&key).unwrap().as_str()
    );

    let puts = blobs(&stub);
    assert_eq!(puts.len(), 2);
    for (put, slot) in puts.iter().zip(slots) {
        assert_eq!(put.method, "PUT");
        assert_eq!(put.header("content-type"), Some("application/octet-stream"));
        assert_eq!(put.header("x-account-id"), Some(account.as_str()));
        assert_eq!(sha256_b64(&put.bytes), slot["ciphertextSha256"]);
        assert_eq!(put.bytes.len() as u64, slot["ciphertextSizeBytes"]);
    }
    let framed = core
        .keystore()
        .decrypt_bytes(&account, &puts[0].bytes, None)
        .expect("sender copy opens");
    let (header, payload) = attframe::parse(&framed).expect("frame");
    assert_eq!(header.filename, "plan.pdf");
    assert_eq!(header.content_type, "application/pdf");
    assert_eq!(header.disposition, "attachment");
    assert_eq!(
        header.plaintext_sha256.as_deref(),
        Some(sha256_b64(&file.bytes).as_str())
    );
    assert_eq!(payload, *file.bytes);

    let sender = copies.sender.expect("sender copy");
    assert_eq!(
        sender.object_key,
        format!("obj-{}", slots[0]["slotId"].as_str().unwrap())
    );
    assert_eq!(sender.ordinal, 3);
    assert_eq!(copies.recipients.len(), 1);
    assert_eq!(
        copies.recipients[RECIPIENT_ACCOUNT].key_fingerprint,
        armored_fingerprint(&key).unwrap()
    );

    let updates = updates.lock().unwrap().clone();
    assert_eq!(updates[0], Update::Encrypting);
    assert!(updates.contains(&Update::Uploading));
    let progress: Vec<f32> = updates
        .iter()
        .filter_map(|u| match u {
            Update::Progress(p) => Some(*p),
            _ => None,
        })
        .collect();
    assert!(progress.len() >= 6, "{progress:?}");
    assert_eq!(progress.last().copied(), Some(1.0));
    assert!(progress.iter().all(|p| (0.0..=1.0).contains(p)));
}

#[tokio::test]
async fn a_refused_file_fails_without_an_automatic_retry() {
    let (stub, core, account, address, _) =
        ready_rig(|_| error("413 Payload Too Large", "payload_too_large")).await;
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        quick(),
        &CancellationToken::new(),
        &|_| {},
    )
    .await;
    assert_eq!(outcome, Outcome::Failed(Failure::Refused));
    assert_eq!(stub.hits(SLOTS), 1);
}

#[tokio::test]
async fn a_dropped_upload_is_retried_once_with_fresh_slots_then_fails() {
    let (stub, core, account, address, _) =
        ready_rig(|_| error("502 Bad Gateway", "bad_gateway")).await;
    let (updates, report) = recorder();
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        quick(),
        &CancellationToken::new(),
        &report,
    )
    .await;
    assert_eq!(outcome, Outcome::Failed(Failure::Transient));
    let slots = slot_requests(&stub);
    assert_eq!(slots.len(), 2);
    assert_ne!(slots[0][0]["slotId"], slots[1][0]["slotId"]);
    assert_eq!(
        updates
            .lock()
            .unwrap()
            .iter()
            .filter(|u| **u == Update::Retrying)
            .count(),
        1
    );
}

#[tokio::test]
async fn a_stale_generation_reloads_keys_and_seals_the_file_again() {
    let (lookup, address, _) = recipient();
    let keys_body = Arc::new(Mutex::new(String::new()));
    let served = keys_body.clone();
    let (stub, core, account) = rig(move |seen, hits| match seen.path.as_str() {
        LOOKUP => reply("200 OK", &lookup),
        "/v1/me/keys" => reply("200 OK", &served.lock().unwrap()),
        SLOTS if hits == 1 => error("409 Conflict", "crypto_generation_stale"),
        SLOTS => grants(seen),
        p if p.starts_with("/blob/") => reply("200 OK", "{}"),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    let key = unlock(&core, &account);
    confirm(&core, &account);
    *keys_body.lock().unwrap() = json!({
        "currentVersion": 1,
        "keys": [{
            "keyVersion": 1,
            "keyFingerprint": key["fingerprint"],
            "publicKeyArmored": key["publicKey"],
            "encryptedPrivateKey": key["encryptedPrivateKey"],
            "privateState": "available",
            "isCurrent": true
        }]
    })
    .to_string();
    let (updates, report) = recorder();
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        Policy {
            auto_retries: 0,
            retry_delay: Duration::from_millis(5),
        },
        &CancellationToken::new(),
        &report,
    )
    .await;
    assert!(matches!(outcome, Outcome::Ready(_)), "{outcome:?}");
    assert_eq!(stub.hits("/v1/me/keys"), 1);
    assert_eq!(stub.hits(SLOTS), 2);
    assert!(!updates.lock().unwrap().contains(&Update::Retrying));
}

#[tokio::test]
async fn a_second_attempt_that_lands_makes_the_file_ready() {
    let puts = std::sync::atomic::AtomicUsize::new(0);
    let (stub, core, account, address, _) = ready_rig(move |_| {
        if puts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            error("502 Bad Gateway", "bad_gateway")
        } else {
            reply("200 OK", "{}")
        }
    })
    .await;
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        quick(),
        &CancellationToken::new(),
        &|_| {},
    )
    .await;
    assert!(matches!(outcome, Outcome::Ready(_)), "{outcome:?}");
    assert_eq!(stub.hits(SLOTS), 2);
}

#[tokio::test]
async fn cancelling_during_the_retry_pause_stops_without_another_put() {
    let (stub, core, account, address, _) =
        ready_rig(|_| error("502 Bad Gateway", "bad_gateway")).await;
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let report = move |u: Update| {
        if u == Update::Retrying {
            trip.cancel();
        }
    };
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        Policy {
            auto_retries: 1,
            retry_delay: Duration::from_secs(60),
        },
        &cancel,
        &report,
    )
    .await;
    assert_eq!(outcome, Outcome::Cancelled);
    assert_eq!(stub.hits(SLOTS), 1);
    assert_eq!(blobs(&stub).len(), 1);
}

#[tokio::test]
async fn removing_a_file_mid_upload_sends_nothing_more() {
    let (stub, core, account, address, _) = ready_rig(|_| reply("200 OK", "{}")).await;
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let report = move |u: Update| {
        if u == Update::Uploading {
            trip.cancel();
        }
    };
    let outcome = upload(
        &core,
        &account,
        &source(10),
        &[address],
        0,
        quick(),
        &cancel,
        &report,
    )
    .await;
    assert_eq!(outcome, Outcome::Cancelled);
    assert!(blobs(&stub).is_empty());
}

#[tokio::test]
async fn a_file_waits_queued_while_eight_uploads_are_open() {
    let (stub, core, account, address, _) = ready_rig(|_| reply("200 OK", "{}")).await;
    let held: Vec<_> = (0..thelemail_api::MAX_OPEN_UPLOADS)
        .map(|_| core.upload_permits().try_acquire().expect("permit"))
        .collect();
    let (updates, report) = recorder();
    let cancel = CancellationToken::new();
    let task = {
        let core = core.clone();
        let cancel = cancel.clone();
        tokio::spawn(async move {
            upload(
                &core,
                &account,
                &source(10),
                &[address],
                0,
                quick(),
                &cancel,
                &report,
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(updates.lock().unwrap().is_empty());
    drop(held);
    assert!(matches!(task.await.unwrap(), Outcome::Ready(_)));
    assert_eq!(blobs(&stub).len(), 2);
    assert_eq!(updates.lock().unwrap()[0], Update::Encrypting);
}

#[tokio::test]
async fn sending_adds_copies_for_new_or_rekeyed_recipients_and_reseals_a_stale_sender_copy() {
    let (stub, core, account, address, key) = ready_rig(|_| reply("200 OK", "{}")).await;
    let stale = |fp: &str| crate::api::send::AttachmentDescriptor {
        ordinal: 0,
        object_key: "old".into(),
        ciphertext_size_bytes: 1,
        ciphertext_sha256: "x".into(),
        key_fingerprint: fp.into(),
    };
    let mut items = vec![Uploaded {
        source: source(10),
        copies: Copies {
            sender: Some(stale("gone")),
            recipients: HashMap::from([(RECIPIENT_ACCOUNT.to_owned(), stale("rotated"))]),
        },
    }];
    let cancel = CancellationToken::new();
    ensure_recipient_copies(
        &core,
        &account,
        &mut items,
        &[address.clone(), "ghost@thelemail.test".into()],
        &Default::default(),
        &cancel,
    )
    .await
    .expect("copies");
    let copies = items[0].copies.clone();
    let sender = copies.sender.clone().unwrap();
    assert_ne!(sender.object_key, "old");
    assert_ne!(sender.key_fingerprint, "gone");
    let rec = &copies.recipients[RECIPIENT_ACCOUNT];
    assert_eq!(rec.key_fingerprint, armored_fingerprint(&key).unwrap());
    assert_ne!(rec.object_key, "old");
    assert_eq!(stub.hits(SLOTS), 1);
    assert_eq!(blobs(&stub).len(), 2);

    ensure_recipient_copies(
        &core,
        &account,
        &mut items,
        &[address],
        &Default::default(),
        &cancel,
    )
    .await
    .expect("nothing to add");
    assert_eq!(stub.hits(SLOTS), 1);

    let attached = compose_attachments(&items);
    assert_eq!(attached[0].filename, "plan.pdf");
    assert_eq!(attached[0].sender_descriptor.as_ref(), Some(&sender));
    assert_eq!(attached[0].recipient_descriptors.len(), 1);
}

#[test]
fn refusals_are_client_errors_other_than_the_retryable_ones() {
    let status = |s: u16| ApiError::from_status(s, None, None);
    for s in [400, 403, 404, 413, 422] {
        assert_eq!(failure_of(&status(s)), Failure::Refused, "{s}");
    }
    for s in [401, 408, 409, 425, 429, 500, 502, 503] {
        assert_eq!(failure_of(&status(s)), Failure::Transient, "{s}");
    }
    assert_eq!(failure_of(&ApiError::Network), Failure::Transient);
}

#[test]
fn inline_sources_frame_their_content_id() {
    let framed = frame(&Source {
        filename: "image.png".into(),
        content_type: String::new(),
        disposition: Disposition::Inline,
        content_id: Some("img-1@thelemail.local".into()),
        bytes: Arc::new(vec![1, 2, 3]),
    })
    .unwrap();
    let (header, payload) = attframe::parse(&framed).unwrap();
    assert_eq!(header.disposition, "inline");
    assert_eq!(header.content_type, "application/octet-stream");
    assert_eq!(header.content_id.as_deref(), Some("img-1@thelemail.local"));
    assert_eq!(payload, [1, 2, 3]);
}
