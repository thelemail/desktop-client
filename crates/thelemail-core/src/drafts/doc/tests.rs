use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
struct Vectors {
    facts: Vec<Fact>,
    autosave: Vec<Autosave>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fact {
    load: String,
    saving: bool,
    failed: bool,
    dirty: bool,
    persisted: bool,
    status: String,
    may_close: bool,
}

#[derive(Deserialize)]
struct Autosave {
    load: String,
    sending: bool,
    allowed: bool,
}

fn load(s: &str) -> DraftLoad {
    match s {
        "loading" => DraftLoad::Loading,
        "failed" => DraftLoad::Failed,
        _ => DraftLoad::Ready,
    }
}

fn status(s: DraftSaveStatus) -> &'static str {
    match s {
        DraftSaveStatus::Loading => "loading",
        DraftSaveStatus::LoadFailed => "load-failed",
        DraftSaveStatus::Idle => "idle",
        DraftSaveStatus::Unsaved => "unsaved",
        DraftSaveStatus::Saving => "saving",
        DraftSaveStatus::Saved => "saved",
        DraftSaveStatus::Failed => "failed",
    }
}

#[test]
fn save_states_and_closing_match_the_web() {
    let v: Vectors = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/compose/draft-save.json"
    )))
    .expect("draft save vectors");
    for f in v.facts {
        let facts = DraftSaveFacts {
            load: load(&f.load),
            saving: f.saving,
            failed: f.failed,
            dirty: f.dirty,
            persisted: f.persisted,
        };
        assert_eq!(status(draft_save_status(facts)), f.status, "{facts:?}");
        assert_eq!(may_close(facts), f.may_close, "{facts:?}");
    }
    for a in v.autosave {
        assert_eq!(autosave_allowed(load(&a.load), a.sending), a.allowed);
    }
}

#[test]
fn a_draft_that_failed_to_upload_closes_only_when_kept_on_the_device() {
    let failed = DraftSaveFacts {
        load: DraftLoad::Ready,
        saving: false,
        failed: true,
        dirty: true,
        persisted: false,
    };
    assert_eq!(closing(failed, true), Closing::Close);
    assert_eq!(closing(failed, false), Closing::Ask);
    let undone = DraftSaveFacts {
        dirty: false,
        ..failed
    };
    assert_eq!(closing(undone, false), Closing::Close);
    let retrying = DraftSaveFacts {
        saving: true,
        ..failed
    };
    assert_eq!(closing(retrying, true), Closing::Stay);
    let typing = DraftSaveFacts {
        failed: false,
        ..failed
    };
    assert_eq!(closing(typing, true), Closing::Stay);
}

fn doc() -> DraftDoc {
    DraftDoc {
        v: DRAFT_DOC_VERSION,
        from: DraftFrom {
            email: "orla@thelemail.test".into(),
            name: "Orla Finch".into(),
        },
        to: recipients(&[
            RecipientChip::from_party(Some("Ada"), "ada@thelemail.test"),
            RecipientChip::from_party(None, " "),
        ]),
        cc: Vec::new(),
        bcc: recipients(&[RecipientChip::from_party(None, "bram@calloway.test")]),
        subject: "Lunch".into(),
        body_html: "<p>Hi</p>".into(),
        body_text: "Hi".into(),
        in_reply_to_message_id: None,
        in_reply_to_header: None,
        references: None,
        reply: None,
        attachments: Vec::new(),
    }
}

#[test]
fn a_draft_document_uses_the_web_field_names() {
    let json: serde_json::Value = serde_json::to_value(doc()).expect("json");
    assert_eq!(
        json,
        serde_json::json!({
            "v": 2,
            "from": { "email": "orla@thelemail.test", "name": "Orla Finch" },
            "to": [{ "name": "Ada", "address": "ada@thelemail.test" }],
            "cc": [],
            "bcc": [{ "address": "bram@calloway.test" }],
            "subject": "Lunch",
            "bodyHtml": "<p>Hi</p>",
            "bodyText": "Hi",
            "attachments": []
        })
    );
}

#[test]
fn a_web_reply_draft_parses_and_an_older_document_drops_its_attachments() {
    let web = br#"{"v":2,"from":{"email":"orla@thelemail.test","name":"Orla"},"to":[{"address":"ada@thelemail.test"}],"cc":[],"bcc":[],"subject":"Re: x","bodyHtml":"","bodyText":"","inReplyToMessageId":"m1","references":["<a@x>"],"reply":{"source":"m1","seed":"s1","mode":"all","quoteRemoved":true},"attachments":[{"filename":"a.txt","mime":"text/plain","size":3,"disposition":"attachment","offset":0,"length":40}]}"#;
    let parsed = parse_doc(web).expect("doc");
    assert_eq!(parsed.reply.as_ref().map(|r| r.mode.as_str()), Some("all"));
    assert_eq!(parsed.attachments.len(), 1);
    let old = br#"{"v":1,"from":{"email":"orla@thelemail.test","name":"Orla"},"to":[],"cc":[],"bcc":[],"subject":"","bodyHtml":"","bodyText":"","attachments":[{"filename":"a.txt","mime":"text/plain","size":3,"disposition":"attachment","offset":0,"length":40}]}"#;
    assert!(parse_doc(old).expect("old").attachments.is_empty());
    let missing = br#"{"v":2,"from":{"email":"o@x.y","name":"O"}}"#;
    assert!(parse_doc(missing).expect("sparse").attachments.is_empty());
}

#[test]
fn worth_saving_follows_the_web_rule_for_new_messages_and_forwards() {
    let mut d = doc();
    assert!(is_worth_saving(&d, false));
    d.to.clear();
    d.bcc.clear();
    d.body_text = "  ".into();
    assert!(is_worth_saving(&d, false));
    assert!(!is_worth_saving(&d, true));
    d.subject = " ".into();
    assert!(!is_worth_saving(&d, false));
}

#[test]
fn the_draft_preview_lists_every_recipient_with_its_kind() {
    let preview: serde_json::Value =
        serde_json::from_slice(&draft_preview(&doc(), 0)).expect("preview");
    assert_eq!(preview["sender"]["display"], "Orla Finch");
    assert_eq!(preview["recipients"][1]["kind"], "bcc");
    assert_eq!(preview["snippet"], "Hi");
    assert_eq!(preview["display_date"], "1970-01-01T00:00:00.000Z");
    assert_eq!(preview["flags"], serde_json::json!({}));
}

#[tokio::test]
async fn a_saved_draft_is_sealed_to_the_account_and_opens_back_to_the_same_document() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("PUT", "/v1/drafts/d-1") => reply(
            "200 OK",
            r#"{"id":"d-1","updatedAt":"2026-12-02T10:00:00Z","attachmentCount":0}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let saved = save(&core, &account, "d-1", &doc(), &Bundle::Keep(Vec::new()))
        .await
        .expect("saved");
    assert_eq!(saved.summary.id, "d-1");
    let put = stub
        .requests()
        .into_iter()
        .find(|s| s.method == "PUT")
        .expect("put");
    let body: serde_json::Value = serde_json::from_str(&put.body).expect("request");
    assert_eq!(body["schemaVersion"], 1);
    let sealed = &body["sealed"];
    let cipher = STANDARD
        .decode(sealed["encryptedBody"].as_str().expect("body"))
        .expect("b64");
    let plain = core
        .keystore()
        .decrypt_bytes(&account, &cipher, None)
        .expect("decrypt");
    assert_eq!(parse_doc(&plain).expect("doc"), doc());
    let preview = STANDARD
        .decode(sealed["encryptedPreview"].as_str().expect("preview"))
        .expect("b64");
    let preview: serde_json::Value = serde_json::from_slice(
        &core
            .keystore()
            .decrypt_bytes(&account, &preview, None)
            .expect("preview decrypt"),
    )
    .expect("preview json");
    assert_eq!(preview["subject"], "Lunch");
    assert_eq!(sealed["attachments"], serde_json::json!([]));
    assert!(body.get("attachments").is_none());
}

#[tokio::test]
async fn a_replaced_bundle_is_uploaded_sealed_and_named_in_the_save() {
    use std::sync::Arc;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use thelemail_mime::Disposition;

    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("POST", "/v1/drafts/d-2/attachments/upload") => reply(
            "200 OK",
            r#"{"uploadId":"u-9","putPath":"/v1/drafts/d-2/attachments/uploads/u-9","expiresAt":"2026-12-02T11:00:00Z"}"#,
        ),
        ("PUT", "/v1/drafts/d-2/attachments/uploads/u-9") => reply("200 OK", "{}"),
        ("PUT", "/v1/drafts/d-2") => reply(
            "200 OK",
            r#"{"id":"d-2","updatedAt":"2026-12-02T10:00:00Z","attachmentCount":2}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);

    let files = vec![
        Source {
            filename: "a.txt".into(),
            content_type: "text/plain".into(),
            disposition: Disposition::Attachment,
            content_id: None,
            bytes: Arc::new(b"abc".to_vec()),
        },
        Source {
            filename: String::new(),
            content_type: "image/png".into(),
            disposition: Disposition::Inline,
            content_id: Some("img-1@thelemail".into()),
            bytes: Arc::new(vec![1, 2, 3, 4]),
        },
    ];
    let saved = save(
        &core,
        &account,
        "d-2",
        &doc(),
        &Bundle::Replace(files.clone()),
    )
    .await
    .expect("saved");
    assert_eq!(saved.metas.len(), 2);
    assert_eq!(saved.metas[1].filename, "attachment");

    let requests = stub.requests();
    let grant = requests.iter().find(|s| s.method == "POST").expect("grant");
    let grant: serde_json::Value = serde_json::from_str(&grant.body).expect("grant body");
    let blob = requests
        .iter()
        .find(|s| s.path.ends_with("/uploads/u-9"))
        .expect("blob");
    assert_eq!(
        grant["ciphertextSizeBytes"].as_u64(),
        Some(blob.bytes.len() as u64)
    );
    assert_eq!(
        grant["ciphertextSha256"],
        crate::send::keys::sha256_b64(&blob.bytes)
    );
    let plain = core
        .keystore()
        .decrypt_bytes(&account, &blob.bytes, None)
        .expect("bundle decrypts");
    let back = super::super::bundle::unpack(&plain, &saved.metas).expect("unpack");
    assert_eq!(back[0], files[0]);
    assert_eq!(back[1].bytes, files[1].bytes);
    assert_eq!(back[1].content_id, files[1].content_id);

    let put = requests
        .iter()
        .find(|s| s.method == "PUT" && s.path == "/v1/drafts/d-2")
        .expect("put");
    let body: serde_json::Value = serde_json::from_str(&put.body).expect("request");
    assert_eq!(
        body["attachments"],
        serde_json::json!({"action":"replace","uploadId":"u-9","count":2})
    );
    let cipher = STANDARD
        .decode(body["sealed"]["encryptedBody"].as_str().expect("body"))
        .expect("b64");
    let doc_back = parse_doc(
        &core
            .keystore()
            .decrypt_bytes(&account, &cipher, None)
            .expect("doc"),
    )
    .expect("doc json");
    assert_eq!(doc_back.attachments, saved.metas);
}

#[tokio::test]
async fn clearing_every_file_sends_a_clear_and_an_empty_doc_list() {
    use crate::directory::tests::{rig, unlock};
    use crate::send::tests::flow::confirm;
    use crate::stub::{error, json as reply};

    let (stub, core, account) = rig(|seen, _| match (seen.method.as_str(), seen.path.as_str()) {
        ("PUT", "/v1/drafts/d-3") => reply(
            "200 OK",
            r#"{"id":"d-3","updatedAt":"2026-12-02T10:00:00Z","attachmentCount":0}"#,
        ),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    unlock(&core, &account);
    confirm(&core, &account);
    for bundle in [Bundle::Clear, Bundle::Replace(Vec::new())] {
        let saved = save(&core, &account, "d-3", &doc(), &bundle)
            .await
            .expect("saved");
        assert!(saved.metas.is_empty());
    }
    let puts: Vec<serde_json::Value> = stub
        .requests()
        .iter()
        .filter(|s| s.method == "PUT")
        .map(|s| serde_json::from_str(&s.body).expect("body"))
        .collect();
    assert_eq!(puts.len(), 2);
    for body in puts {
        assert_eq!(body["attachments"], serde_json::json!({"action":"clear"}));
    }
}

#[tokio::test]
async fn a_locked_account_cannot_save_a_draft() {
    use crate::directory::tests::rig;
    use crate::stub::error;

    let (stub, core, account) = rig(|_, _| error("404 Not Found", "not_found")).await;
    assert!(
        save(&core, &account, "d-1", &doc(), &Bundle::Keep(Vec::new()))
            .await
            .is_err()
    );
    assert!(stub.requests().iter().all(|s| s.method != "PUT"));
}
