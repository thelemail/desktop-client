use serde::{Deserialize, Serialize};
use thelemail_api::UploadTarget;

use super::send::SendEnvelope;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipientParty {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedCopy {
    pub encrypted_body: String,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitMessageRequest {
    pub idempotency_key: String,
    pub schema_version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: Vec<RecipientParty>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cc: Option<Vec<RecipientParty>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bcc: Option<Vec<RecipientParty>>,
    pub subject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to_header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<SendEnvelope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted_copies: Option<Vec<EncryptedCopy>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecipientStatus {
    Encrypted,
    Downgraded,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SubmitRecipient {
    pub address: String,
    pub status: RecipientStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitMessageResponse {
    pub message_id: String,
    pub enqueued_at: String,
    #[serde(default)]
    pub recipients: Vec<SubmitRecipient>,
    #[serde(default)]
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub scheduled_send_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmissionIntent {
    pub intent_id: String,
    pub upload_url: String,
    pub message_id: String,
    pub message_id_header: String,
    pub date: String,
    pub from: RecipientParty,
    pub to: Vec<RecipientParty>,
    #[serde(default)]
    pub cc: Vec<RecipientParty>,
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub scheduled_at: Option<String>,
    pub expires_at: String,
    pub max_message_bytes: u64,
    #[serde(default)]
    pub recipients: Vec<SubmitRecipient>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmitOutcome {
    Accepted(SubmitMessageResponse),
    Intent(Box<SubmissionIntent>),
}

pub async fn submit(
    api: Api<'_>,
    account_id: &str,
    req: &SubmitMessageRequest,
) -> Result<SubmitOutcome, ApiError> {
    let body: serde_json::Value = api
        .json(
            account_id,
            Call::post("/v1/messages").json(req).submission(),
        )
        .await?;
    if body.get("intentId").is_some() {
        serde_json::from_value(body)
            .map(|i| SubmitOutcome::Intent(Box::new(i)))
            .map_err(|e| ApiError::Decode(e.to_string()))
    } else {
        serde_json::from_value(body)
            .map(SubmitOutcome::Accepted)
            .map_err(|e| ApiError::Decode(e.to_string()))
    }
}

pub async fn upload_intent_message(
    api: Api<'_>,
    account_id: &str,
    intent: &SubmissionIntent,
    message: &[u8],
) -> Result<SubmitMessageResponse, ApiError> {
    let resp = api
        .upload(
            account_id,
            UploadTarget::Submission,
            &intent.upload_url,
            "message/rfc822",
            message,
        )
        .await?;
    serde_json::from_slice(&resp.body).map_err(|e| ApiError::Decode(e.to_string()))
}
