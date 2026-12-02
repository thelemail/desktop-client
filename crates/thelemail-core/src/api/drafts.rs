use serde::{Deserialize, Serialize};

use super::messages::BlobPointer;
use super::send::SendEnvelope;
use super::{Api, ApiError, Call};

pub const PAGE: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftListItem {
    pub id: String,
    pub updated_at: String,
    pub encrypted_preview: String,
    #[serde(default)]
    pub preview_key_fingerprint: Option<String>,
    pub attachment_count: u32,
    pub schema_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftPage {
    pub items: Vec<DraftListItem>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    cursor: Option<&str>,
) -> Result<DraftPage, ApiError> {
    let mut path = format!("/v1/drafts?limit={PAGE}");
    if let Some(cursor) = cursor {
        path.push_str("&cursor=");
        path.extend(url::form_urlencoded::byte_serialize(cursor.as_bytes()));
    }
    api.json(account_id, Call::get(path)).await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRequest {
    pub schema_version: u32,
    pub sealed: SendEnvelope,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftSummary {
    pub id: String,
    pub updated_at: String,
    #[serde(default)]
    pub attachment_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftDetail {
    pub id: String,
    pub updated_at: String,
    #[serde(default)]
    pub schema_version: u32,
    pub body: BlobPointer,
    #[serde(default)]
    pub attachments_bundle: Option<BlobPointer>,
}

fn draft_path(id: &str) -> String {
    let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    format!("/v1/drafts/{id}")
}

pub async fn get(api: Api<'_>, account_id: &str, id: &str) -> Result<DraftDetail, ApiError> {
    api.json(account_id, Call::get(draft_path(id))).await
}

pub async fn put(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    req: &DraftRequest,
) -> Result<DraftSummary, ApiError> {
    api.json(account_id, Call::put(draft_path(id)).json(req))
        .await
}

pub async fn delete(api: Api<'_>, account_id: &str, id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete(draft_path(id))).await
}
