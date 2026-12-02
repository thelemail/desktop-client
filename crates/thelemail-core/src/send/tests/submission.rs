use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use thelemail_api::Net;
use thelemail_mime::{MimeArgs, Party};

use crate::Core;
use crate::api::submission::{
    RecipientParty, RecipientStatus, SubmissionIntent, SubmitMessageRequest, SubmitOutcome, submit,
};
use crate::send::error::{Refusal, SendError};
use crate::send::submission::{deliver_cleartext, intent_message};
use crate::stub::{ACCOUNT, Seen, Stub, error, json as reply, refreshed};

const UPLOAD: &str = "/v1/submission/intents/i-1/message";

fn intent_json() -> serde_json::Value {
    json!({
        "intentId": "i-1",
        "uploadUrl": UPLOAD,
        "messageId": "m-9",
        "messageIdHeader": "<srv-9@thelemail.test>",
        "date": "Tue, 01 Dec 2026 09:05:09 +0000",
        "from": {"name": "Ada Calloway", "address": "ada@thelemail.test"},
        "to": [{"address": "bo@example.org"}],
        "cc": [{"name": "Cy", "address": "cy@example.org"}],
        "inReplyTo": "<parent@example.org>",
        "references": ["<root@example.org>", "<parent@example.org>"],
        "expiresAt": "2026-12-01T09:20:09Z",
        "maxMessageBytes": 4096,
        "recipients": [{"address": "bo@example.org", "status": "downgraded"}]
    })
}

fn intent() -> SubmissionIntent {
    serde_json::from_value(intent_json()).unwrap()
}

async fn core(route: impl Fn(&Seen, usize) -> String + Send + Sync + 'static) -> (Stub, Arc<Core>) {
    let stub = Stub::start(route).await;
    let core = Arc::new(Core::with_net(Net::new(stub.config()).expect("net")));
    core.auth()
        .adopt(ACCOUNT, "t1", Duration::from_secs(900), None);
    (stub, core)
}

fn request() -> SubmitMessageRequest {
    SubmitMessageRequest {
        idempotency_key: "k-1".into(),
        schema_version: 1,
        from: Some("ada@thelemail.test".into()),
        to: vec![RecipientParty {
            name: None,
            address: "bo@example.org".into(),
        }],
        cc: None,
        bcc: None,
        subject: "Plans".into(),
        reply_to: None,
        in_reply_to_header: None,
        references: None,
        sent: None,
        sent_message_id: None,
        encrypted_copies: None,
        scheduled_at: None,
    }
}

fn accepted() -> String {
    reply(
        "200 OK",
        r#"{"messageId":"m-9","enqueuedAt":"2026-12-01T09:05:10Z","recipients":[{"address":"bo@example.org","status":"downgraded"}]}"#,
    )
}

#[tokio::test]
async fn a_submission_answers_with_an_intent_or_an_acceptance() {
    let body = intent_json().to_string();
    let (stub, core) = core(move |s, _| match s.body.contains("intent-please") {
        true => reply("202 Accepted", &body),
        false => accepted(),
    })
    .await;
    let SubmitOutcome::Accepted(done) = submit(core.api(), ACCOUNT, &request()).await.unwrap()
    else {
        panic!("expected an acceptance")
    };
    assert_eq!(done.recipients[0].status, RecipientStatus::Downgraded);
    let asks = SubmitMessageRequest {
        subject: "intent-please".into(),
        ..request()
    };
    let SubmitOutcome::Intent(got) = submit(core.api(), ACCOUNT, &asks).await.unwrap() else {
        panic!("expected an intent")
    };
    assert_eq!(*got, intent());
    let seen = stub.requests();
    assert!(
        seen.iter()
            .all(|s| s.method == "POST" && s.path == "/v1/messages")
    );
    let sent: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(sent["idempotencyKey"], "k-1");
    assert!(sent.get("cc").is_none() && sent.get("sent").is_none());
}

#[tokio::test]
async fn the_cleartext_goes_up_once_with_the_session_and_server_headers() {
    let (stub, core) = core(|s, _| match s.path.as_str() {
        UPLOAD => accepted(),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    let args = MimeArgs {
        from_name: "Ada".into(),
        from_address: "ada@thelemail.test".into(),
        to: vec![Party::new("", "someone-else@example.org")],
        bcc: vec![Party::new("", "hidden@example.org")],
        subject: "Plans".into(),
        body: "See you".into(),
        message_id: "local".into(),
        ..MimeArgs::default()
    };
    let message = intent_message(&intent(), &args, &mut thelemail_mime::RandomBoundaries);
    let text = String::from_utf8(message.clone()).unwrap();
    assert!(text.starts_with("From: \"Ada Calloway\" <ada@thelemail.test>\r\nTo: bo@example.org\r\nCc: \"Cy\" <cy@example.org>\r\n"));
    assert!(text.contains("\r\nDate: Tue, 01 Dec 2026 09:05:09 +0000\r\n"));
    assert!(text.contains("\r\nMessage-ID: <srv-9@thelemail.test>\r\n"));
    assert!(text.contains("\r\nReferences: <root@example.org> <parent@example.org>\r\n"));
    assert!(!text.contains("hidden@example.org") && !text.contains("someone-else"));

    let done = deliver_cleartext(&core, ACCOUNT, &intent(), &message)
        .await
        .unwrap();
    assert_eq!(done.message_id, "m-9");
    let seen = stub.requests();
    assert_eq!(seen.len(), 1);
    let put = &seen[0];
    assert_eq!(put.method, "PUT");
    assert_eq!(put.path, UPLOAD);
    assert_eq!(put.header("content-type"), Some("message/rfc822"));
    assert_eq!(put.header("authorization"), Some("Bearer t1"));
    assert_eq!(put.header("x-account-id"), Some(ACCOUNT));
    assert_eq!(put.header("x-client"), Some("desktop"));
    assert!(put.header("x-device-id").is_some());
    assert_eq!(put.body.as_bytes(), message.as_slice());
}

#[tokio::test]
async fn an_expired_session_is_renewed_once_for_the_upload() {
    let (stub, core) = core(|s, _| match s.path.as_str() {
        "/v1/auth/refresh" => refreshed("t2"),
        UPLOAD if s.header("authorization") == Some("Bearer t2") => accepted(),
        UPLOAD => error("401 Unauthorized", "unauthorized"),
        _ => error("404 Not Found", "not_found"),
    })
    .await;
    deliver_cleartext(&core, ACCOUNT, &intent(), b"From: a\r\n\r\nx")
        .await
        .unwrap();
    assert_eq!(stub.hits(UPLOAD), 2);
    assert_eq!(stub.hits("/v1/auth/refresh"), 1);
}

#[tokio::test]
async fn oversized_or_foreign_uploads_never_leave_and_refusals_map() {
    let (stub, core) = core(|_, _| error("404 Not Found", "intent_not_found")).await;
    let big = vec![b'x'; 4097];
    assert_eq!(
        deliver_cleartext(&core, ACCOUNT, &intent(), &big).await,
        Err(SendError::Rejected {
            refusal: Some(Refusal::TooLarge),
            message: None
        })
    );
    let foreign = SubmissionIntent {
        upload_url: "//evil.test/v1/submission/intents/i-1/message".into(),
        ..intent()
    };
    assert_eq!(
        deliver_cleartext(&core, ACCOUNT, &foreign, b"x").await,
        Err(SendError::Network)
    );
    let absolute = SubmissionIntent {
        upload_url: "https://evil.test/x".into(),
        ..intent()
    };
    assert_eq!(
        deliver_cleartext(&core, ACCOUNT, &absolute, b"x").await,
        Err(SendError::Network)
    );
    assert!(stub.requests().is_empty());
    assert_eq!(
        deliver_cleartext(&core, ACCOUNT, &intent(), b"x").await,
        Err(SendError::Rejected {
            refusal: Some(Refusal::UploadExpired),
            message: None
        })
    );
}
