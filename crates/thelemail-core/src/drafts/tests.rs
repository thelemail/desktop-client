use std::time::Duration;

use super::*;
use crate::api::drafts as draft_api;
use crate::stub::{ACCOUNT, Stub, json};

async fn core_with(stub: &Stub) -> Arc<Core> {
    let core = Arc::new(Core::with_net(
        thelemail_api::Net::new(stub.config()).expect("net"),
    ));
    core.auth()
        .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
    core
}

#[test]
fn a_draft_page_parses_with_and_without_a_cursor() {
    let page: DraftPage = serde_json::from_str(
        r#"{"items":[{"id":"d1","updatedAt":"2026-11-30T10:00:00Z","encryptedPreview":"AAAA","previewKeyFingerprint":"FP","attachmentCount":2,"schemaVersion":1}],"nextCursor":"next"}"#,
    )
    .expect("page");
    assert_eq!(page.items[0].attachment_count, 2);
    assert_eq!(page.next_cursor.as_deref(), Some("next"));
    let last: DraftPage = serde_json::from_str(r#"{"items":[]}"#).expect("last");
    assert_eq!(last.next_cursor, None);
}

#[tokio::test]
async fn drafts_ask_for_the_first_page_and_escape_a_cursor() {
    let stub = Stub::start(|_, _| json("200 OK", r#"{"items":[]}"#)).await;
    let core = core_with(&stub).await;
    draft_api::list(core.api(), ACCOUNT, None)
        .await
        .expect("first");
    draft_api::list(core.api(), ACCOUNT, Some("a b/c"))
        .await
        .expect("next");
    let paths: Vec<_> = stub.requests().into_iter().map(|s| s.path).collect();
    assert_eq!(
        paths,
        ["/v1/drafts?limit=50", "/v1/drafts?limit=50&cursor=a+b%2Fc"]
    );
}

#[tokio::test]
async fn a_hint_before_anything_asked_for_drafts_loads_nothing() {
    let stub = Stub::start(|_, _| json("200 OK", r#"{"items":[]}"#)).await;
    let core = core_with(&stub).await;
    refresh(&core, ACCOUNT);
    tokio::task::yield_now().await;
    assert!(stub.requests().is_empty());
    load(&core, ACCOUNT).await;
    assert_eq!(
        core.drafts().get(ACCOUNT),
        Resource::Loaded(DraftPage::default())
    );
}
