use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDescriptor {
    pub ordinal: u32,
    pub object_key: String,
    pub ciphertext_size_bytes: u64,
    pub ciphertext_sha256: String,
    pub key_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendEnvelope {
    pub encrypted_preview: String,
    pub preview_key_fingerprint: String,
    pub encrypted_body: String,
    pub body_key_fingerprint: String,
    pub body_sha256: String,
    pub body_size_bytes: u64,
    pub attachments: Vec<AttachmentDescriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRecipient {
    pub account_id: String,
    pub envelope: SendEnvelope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardCopy {
    pub read_delegation_id: String,
    pub recipient_account_id: String,
    pub encrypted_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalSendRequest {
    pub idempotency_key: String,
    pub schema_version: u32,
    pub source: &'static str,
    pub sent: SendEnvelope,
    pub recipients: Vec<SendRecipient>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forward_copies: Option<Vec<ForwardCopy>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forward_reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternalSendResponse {
    pub message_id: String,
    pub stored_at: String,
    #[serde(default)]
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub scheduled_send_id: Option<String>,
}

pub async fn send_internal(
    api: Api<'_>,
    account_id: &str,
    req: &InternalSendRequest,
) -> Result<InternalSendResponse, ApiError> {
    api.json(account_id, Call::post("/v1/messages").json(req))
        .await
}
