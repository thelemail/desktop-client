use std::collections::HashMap;

use serde::Deserialize;
use thelemail_mime::Party;

use super::error::SendError;
use super::internal::release_date;
use super::preview::{PreviewInput, build_preview, encode};
use crate::api::ApiError;
use crate::compose::signature::{ImageSource, OpenedImage, pack_body_for_send};

mod external;
pub(crate) mod flow;
mod submission;
mod vectors;
mod view;

const VECTORS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/send/vectors.json"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErrorCase {
    status: u16,
    envelope: Option<serde_json::Value>,
    code: String,
    retry_after_seconds: Option<u64>,
}

#[derive(Deserialize)]
struct WireParty {
    display: String,
    address: String,
}

#[derive(Deserialize)]
struct WireCalendar {
    method: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePreviewInput {
    to: Vec<WireParty>,
    #[serde(default)]
    cc: Vec<WireParty>,
    #[serde(default)]
    bcc: Vec<WireParty>,
    subject: String,
    body: String,
    from_email: String,
    from_name: Option<String>,
    calendar: Option<WireCalendar>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewCase {
    input: WirePreviewInput,
    with_bcc: String,
    without_bcc: String,
}

#[derive(Deserialize)]
struct ReleaseCase {
    input: String,
    ms: Option<i64>,
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    errors: Vec<ErrorCase>,
    network: String,
    now_ms: i64,
    previews: Vec<PreviewCase>,
    releases: Vec<ReleaseCase>,
}

fn vectors() -> Vectors {
    serde_json::from_str(&std::fs::read_to_string(VECTORS).expect("send vectors")).expect("parse")
}

fn parties(list: &[WireParty]) -> Vec<Party> {
    list.iter()
        .map(|p| Party::new(p.display.clone(), p.address.clone()))
        .collect()
}

#[test]
fn api_failures_map_to_the_web_send_errors() {
    let v = vectors();
    for c in &v.errors {
        let body = c.envelope.as_ref().map(|e| e.to_string());
        let err = ApiError::from_status(c.status, None, body.as_deref().map(str::as_bytes));
        let mapped = SendError::from_api(&err);
        assert_eq!(mapped.code(), c.code, "{} {:?}", c.status, c.envelope);
        let retry = match &mapped {
            SendError::RateLimited {
                retry_after_seconds,
                ..
            } => Some(*retry_after_seconds),
            SendError::ServerError {
                scanner_retry_after_seconds,
                ..
            } => *scanner_retry_after_seconds,
            _ => None,
        };
        assert_eq!(
            retry, c.retry_after_seconds,
            "{} {:?}",
            c.status, c.envelope
        );
    }
    assert_eq!(SendError::from_api(&ApiError::Network).code(), v.network);
}

#[test]
fn previews_serialize_like_the_web_client() {
    let v = vectors();
    for c in &v.previews {
        let (to, cc, bcc) = (
            parties(&c.input.to),
            parties(&c.input.cc),
            parties(&c.input.bcc),
        );
        let from_name = c
            .input
            .from_name
            .clone()
            .unwrap_or_else(|| c.input.from_email.clone());
        let input = PreviewInput {
            from_name: &from_name,
            from_address: &c.input.from_email,
            to: &to,
            cc: &cc,
            bcc: &bcc,
            subject: &c.input.subject,
            body: &c.input.body,
            calendar_method: c.input.calendar.as_ref().map(|c| c.method.as_str()),
        };
        let with = String::from_utf8(encode(&build_preview(&input, true, v.now_ms))).unwrap();
        let without = String::from_utf8(encode(&build_preview(&input, false, v.now_ms))).unwrap();
        assert_eq!(with, c.with_bcc);
        assert_eq!(without, c.without_bcc);
    }
}

#[test]
fn release_dates_follow_the_web_rules() {
    for c in vectors().releases {
        let input = (!c.input.is_empty()).then_some(c.input.as_str());
        match (release_date(input, 7), c.ms, c.error) {
            (Ok(ms), Some(want), None) => assert_eq!(ms, want, "{}", c.input),
            (Ok(ms), None, None) => assert_eq!(ms, 7),
            (Err(e), None, Some(code)) => assert_eq!(e.code(), code, "{}", c.input),
            (got, ms, err) => panic!("{}: {got:?} vs {ms:?} {err:?}", c.input),
        }
    }
}

#[derive(Deserialize)]
struct FixtureImage {
    #[serde(rename = "contentType")]
    content_type: String,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureRelated {
    content_id: String,
    content_type: String,
    bytes: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackCase {
    input: String,
    body_html: Option<String>,
    related: Vec<FixtureRelated>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackFixture {
    stamp_ms: i64,
    images: HashMap<String, FixtureImage>,
    cases: Vec<PackCase>,
}

struct Images<'a>(&'a HashMap<String, FixtureImage>);

impl ImageSource for Images<'_> {
    async fn fetch(&mut self, object_key: &str) -> Option<OpenedImage> {
        self.0.get(object_key).map(|i| OpenedImage {
            bytes: i.bytes.clone(),
            content_type: i.content_type.clone(),
        })
    }
}

#[tokio::test]
async fn bodies_pack_signature_images_like_the_web_client() {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/render/signature-pack.json"
    ))
    .expect("fixture");
    let fixture: PackFixture = serde_json::from_str(&raw).expect("parse");
    for c in &fixture.cases {
        let packed = pack_body_for_send(
            Some(c.input.as_str()),
            fixture.stamp_ms,
            &mut Images(&fixture.images),
        )
        .await;
        assert_eq!(packed.body_html, c.body_html, "{}", c.input);
        assert_eq!(packed.related_parts.len(), c.related.len(), "{}", c.input);
        for (got, want) in packed.related_parts.iter().zip(&c.related) {
            assert_eq!(got.content_id, want.content_id);
            assert_eq!(got.content_type, want.content_type);
            assert_eq!(got.bytes, want.bytes);
        }
    }
    let none = pack_body_for_send(None, 0, &mut Images(&fixture.images)).await;
    assert_eq!(none.body_html, None);
}
