use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use thelemail_keystore::attframe;

use super::*;
use crate::Core;
use crate::directory::tests::{rig, unlock};
use crate::send::keys::sha256_b64;
use crate::send::tests::flow::confirm;
use crate::stub::{Seen, Stub, error, json as reply, no_content};

const SLOTS: &str = "/v1/attachments/upload-urls";
const IMPORT: &str = "/v1/messages/import";
const IMAGES: &str = "/v1/images/fetch";
const BIMI: &str = "/v1/bimi/resolve";
const PNG: &[u8] = b"\x89PNG-remote";

const EML: &str = "From: \"Ada Calloway\" <ada@calloway.test>\r\n\
To: bea@thelemail.test\r\n\
Cc: \"Cy\" <cy@calloway.test>\r\n\
Subject: Quarterly figures\r\n\
Date: Tue, 03 Nov 2026 09:30:00 +0100\r\n\
Message-ID: <q3@calloway.test>\r\n\
In-Reply-To: <q2@calloway.test>\r\n\
References: <q1@calloway.test> <q2@calloway.test>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=outer\r\n\
\r\n\
--outer\r\n\
Content-Type: multipart/related; boundary=rel\r\n\
\r\n\
--rel\r\n\
Content-Type: multipart/alternative; boundary=alt\r\n\
\r\n\
--alt\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
\r\n\
The   figures\r\n\
are in.\r\n\
--alt\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>The figures <img src=\"cid:logo@calloway.test\"><img src=\"https://cdn.calloway.test/chart.png\"><img src=\"https://cdn.calloway.test/chart.png\"><img src=\"https://cdn.calloway.test/gone.png\"></p>\r\n\
--alt--\r\n\
--rel\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo@calloway.test>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--rel--\r\n\
--outer\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"figures.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQ=\r\n\
--outer--\r\n";

fn grants(seen: &Seen) -> String {
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    let slots: Vec<Value> = body["slots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let id = s["slotId"].as_str().unwrap();
            json!({"slotId": id, "objectKey": format!("obj-{id}"), "putPath": format!("/blob/{id}")})
        })
        .collect();
    reply("200 OK", &json!({ "slots": slots }).to_string())
}

fn route(existing: bool, import_status: Option<&'static str>) -> impl Fn(&Seen, usize) -> String {
    move |seen, _| {
        match seen.path.as_str() {
        SLOTS => grants(seen),
        p if p.starts_with("/blob/") => no_content(),
        IMAGES => reply(
            "200 OK",
            &json!({"images": [{
                "url": "https://cdn.calloway.test/chart.png",
                "contentType": "image/png",
                "dataBase64": STANDARD.encode(PNG),
            }]})
            .to_string(),
        ),
        BIMI => reply("200 OK", r#"{"eligible":["calloway.test"]}"#),
        IMPORT => match import_status {
            Some(status) => error(status, "refused"),
            None => reply(
                "200 OK",
                &json!({"messageId": "m-1", "storedAt": "2026-11-03T08:30:00Z", "existing": existing})
                    .to_string(),
            ),
        },
        _ => error("404 Not Found", "not_found"),
    }
    }
}

async fn ready(existing: bool, import_status: Option<&'static str>) -> (Stub, Arc<Core>, String) {
    let (stub, core, account) = rig(route(existing, import_status)).await;
    unlock(&core, &account);
    confirm(&core, &account);
    (stub, core, account)
}

fn body(seen: &Seen) -> Value {
    serde_json::from_str(&seen.body).unwrap()
}

fn last(stub: &Stub, path: &str) -> Seen {
    stub.requests()
        .into_iter()
        .rev()
        .find(|s| s.path == path)
        .unwrap_or_else(|| panic!("no request to {path}"))
}

fn blob(stub: &Stub, object_key: &str) -> Vec<u8> {
    let id = object_key.strip_prefix("obj-").unwrap();
    last(stub, &format!("/blob/{id}")).bytes
}

fn open(core: &Core, account: &str, cipher: &[u8]) -> Vec<u8> {
    core.keystore()
        .decrypt_bytes(account, cipher, None)
        .expect("decrypts")
}

#[tokio::test]
async fn an_eml_is_sealed_to_self_uploaded_and_imported_at_its_own_date() {
    let (stub, core, account) = ready(false, None).await;
    let raw = Arc::new(EML.as_bytes().to_vec());
    let response = import_eml(&core, &account, raw.clone())
        .await
        .expect("imported");
    assert_eq!(response.message_id, "m-1");
    assert!(!response.existing);

    let request = body(&last(&stub, IMPORT));
    assert_eq!(request["schemaVersion"], 1);
    assert_eq!(request["storedAt"], "2026-11-03T08:30:00.000Z");
    assert_eq!(request["contentHash"], sha256_b64(&raw));
    assert_eq!(request["externalMessageId"], "<q3@calloway.test>");
    assert_eq!(request["inReplyToHeader"], "<q2@calloway.test>");
    assert_eq!(
        request["references"],
        json!(["<q1@calloway.test>", "<q2@calloway.test>"])
    );

    let sent = &request["sent"];
    let preview = open(
        &core,
        &account,
        &STANDARD
            .decode(sent["encryptedPreview"].as_str().unwrap())
            .unwrap(),
    );
    let preview: Value = serde_json::from_slice(&preview).unwrap();
    assert_eq!(preview["subject"], "Quarterly figures");
    assert_eq!(preview["sender"]["address"], "ada@calloway.test");
    assert_eq!(preview["snippet"], "The figures are in.");
    assert_eq!(preview["display_date"], "2026-11-03T08:30:00.000Z");
    assert_eq!(
        preview["flags"],
        json!({"imported": true, "bimi_domain": "calloway.test"})
    );
    let kinds: Vec<&str> = preview["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["to", "cc"]);

    let body_object = sent["bodyObjectKey"].as_str().unwrap();
    let cipher = blob(&stub, body_object);
    assert_eq!(sent["bodySha256"], sha256_b64(&cipher));
    assert_eq!(sent["bodySizeBytes"], cipher.len());
    let rebuilt = thelemail_mime::parse_import(&open(&core, &account, &cipher)).expect("mime");
    let html = rebuilt.html.expect("html");
    assert!(html.contains(
        "<img src=\"cid:ri-0@thelemail.import\"><img src=\"cid:ri-0@thelemail.import\">"
    ));
    assert!(html.contains("src=\"https://cdn.calloway.test/gone.png\""));
    let cids: Vec<(&str, &[u8])> = rebuilt
        .attachments
        .iter()
        .map(|a| {
            (
                a.content_id.as_deref().unwrap_or_default(),
                a.bytes.as_slice(),
            )
        })
        .collect();
    assert_eq!(cids.len(), 2);
    assert_eq!(cids[0].0, "logo@calloway.test");
    assert_eq!(cids[1], ("ri-0@thelemail.import", PNG));
    assert_eq!(rebuilt.subject, "Quarterly figures");
    assert_eq!(rebuilt.date_ms, Some(1_793_694_600_000));

    let attachments = request["attachments"].as_array().unwrap();
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0]["ordinal"], 0);
    assert_eq!(attachments[0]["isInline"], false);
    let framed = open(
        &core,
        &account,
        &blob(&stub, attachments[0]["objectKey"].as_str().unwrap()),
    );
    let (header, payload) = attframe::parse(&framed).expect("framed");
    assert_eq!(header.filename, "figures.pdf");
    assert_eq!(payload, b"%PDF-1.4");
}

#[tokio::test]
async fn files_over_the_limit_never_reach_the_server() {
    let (stub, core, account) = ready(false, None).await;
    let raw = Arc::new(vec![b'a'; MAX_EML_BYTES + 1]);
    assert!(matches!(
        import_eml(&core, &account, raw).await,
        Err(ImportError::TooLarge { .. })
    ));
    assert!(stub.requests().is_empty());
}

#[tokio::test]
async fn a_locked_vault_stops_before_anything_is_uploaded() {
    let (stub, core, account) = rig(route(false, None)).await;
    let raw = Arc::new(EML.as_bytes().to_vec());
    assert_eq!(
        import_eml(&core, &account, raw).await,
        Err(ImportError::Locked)
    );
    assert_eq!(stub.hits(SLOTS), 0);
}

fn snapshot(core: &Core, account: &str) -> ImportSnapshot {
    watch(core, account).borrow().clone()
}

#[tokio::test]
async fn a_batch_imports_each_new_file_once_and_reports_duplicates() {
    let (stub, core, account) = ready(true, None).await;
    let eml = EML.as_bytes().to_vec();
    let added = add_files(
        &core,
        &account,
        vec![
            ("a.eml".into(), eml.clone()),
            ("again.eml".into(), eml.clone()),
            ("broken.eml".into(), Vec::new()),
        ],
    )
    .expect("queued");
    assert_eq!(added, 2);
    assert_eq!(snapshot(&core, &account).pending(), 2);

    run(&core, &account).await;

    let after = snapshot(&core, &account);
    assert!(!after.running && !after.locked);
    assert_eq!(after.duplicates(), 1);
    assert_eq!(after.failed(), 1);
    assert_eq!(after.pending(), 0);
    assert_eq!(stub.hits(IMPORT), 1);

    assert_eq!(
        add_files(&core, &account, vec![("a.eml".into(), eml)]).unwrap(),
        0
    );
    clear_finished(&core, &account);
    assert!(snapshot(&core, &account).items.is_empty());
}

#[tokio::test]
async fn refusals_are_kept_per_file_and_a_failed_file_can_be_queued_again() {
    let (_stub, core, account) = ready(false, Some("402 Payment Required")).await;
    add_files(
        &core,
        &account,
        vec![("a.eml".into(), EML.as_bytes().to_vec())],
    )
    .unwrap();
    run(&core, &account).await;
    let after = snapshot(&core, &account);
    assert_eq!(after.items[0].failure, Some(Failure::SubscriptionRequired));

    core.imports().forget(&account);
    let reloaded = snapshot(&core, &account);
    assert_eq!(reloaded.items[0].status, FileStatus::Failed);
    assert_eq!(
        reloaded.items[0].failure,
        Some(Failure::SubscriptionRequired)
    );

    assert_eq!(
        add_files(
            &core,
            &account,
            vec![("a.eml".into(), EML.as_bytes().to_vec())]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        snapshot(&core, &account).items[0].status,
        FileStatus::Queued
    );
}

#[tokio::test]
async fn a_lock_mid_run_leaves_the_file_queued_for_later() {
    let (stub, core, account) = rig(route(false, None)).await;
    add_files(
        &core,
        &account,
        vec![("a.eml".into(), EML.as_bytes().to_vec())],
    )
    .unwrap();
    run(&core, &account).await;
    let after = snapshot(&core, &account);
    assert!(after.locked);
    assert_eq!(after.items[0].status, FileStatus::Queued);
    assert_eq!(stub.hits(IMPORT), 0);
}

#[test]
fn failure_codes_round_trip() {
    for failure in [
        Failure::TooLarge,
        Failure::TooManyAttachments(140),
        Failure::Parse,
        Failure::QuotaExceeded,
        Failure::SubscriptionRequired,
        Failure::FileUnavailable,
        Failure::KeyUnverified,
        Failure::KeyUnchecked,
        Failure::Other,
    ] {
        assert_eq!(Failure::from_code(&failure.code()), failure);
    }
}

#[test]
fn an_html_only_snippet_drops_tags_and_keeps_a_stray_bracket() {
    let eml = thelemail_mime::ImportedEml {
        html: Some("<p>Hello\n  <b>there</b></p> 3 < 4".into()),
        ..Default::default()
    };
    assert_eq!(build::snippet(&eml), "Hello there 3 < 4");
    let long = thelemail_mime::ImportedEml {
        text: Some("ab ".repeat(200)),
        ..Default::default()
    };
    assert_eq!(build::snippet(&long).encode_utf16().count(), 280);
}
