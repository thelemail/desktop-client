use serde::Deserialize;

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
