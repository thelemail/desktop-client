use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedCopy {
    pub encrypted_preview: String,
    pub preview_key_fingerprint: String,
    pub body_object_key: String,
    pub body_key_fingerprint: String,
    pub body_sha256: String,
    pub body_size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAttachmentDescriptor {
    pub ordinal: u32,
    pub object_key: String,
    pub ciphertext_size_bytes: u64,
    pub ciphertext_sha256: String,
    pub key_fingerprint: String,
    pub is_inline: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_id_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    pub schema_version: u32,
    pub stored_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_message_id: Option<String>,
    pub content_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<String>>,
    pub sent: ImportedCopy,
    pub attachments: Vec<ImportAttachmentDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResponse {
    pub message_id: String,
    #[serde(default)]
    pub stored_at: String,
    #[serde(default)]
    pub existing: bool,
}

pub async fn import_message(
    api: Api<'_>,
    account_id: &str,
    request: &ImportRequest,
) -> Result<ImportResponse, ApiError> {
    api.json(account_id, Call::post("/v1/messages/import").json(request))
        .await
}

#[derive(Serialize)]
struct ResolveBimi<'a> {
    domains: &'a [String],
}

#[derive(Deserialize)]
struct Resolved {
    #[serde(default)]
    eligible: Vec<String>,
}

pub async fn resolve_bimi(
    api: Api<'_>,
    account_id: &str,
    domains: &[String],
) -> Result<Vec<String>, ApiError> {
    let resolved: Resolved = api
        .json(
            account_id,
            Call::post("/v1/bimi/resolve").json(&ResolveBimi { domains }),
        )
        .await?;
    Ok(resolved.eligible)
}
