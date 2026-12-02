use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SlotRole {
    Sender,
    Recipient,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotRequest {
    pub slot_id: String,
    pub role: SlotRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipient_account_id: Option<String>,
    pub ordinal: u32,
    pub ciphertext_size_bytes: u64,
    pub ciphertext_sha256: String,
    pub key_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotGrant {
    pub slot_id: String,
    pub object_key: String,
    pub put_path: String,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Serialize)]
struct SlotsBody<'a> {
    slots: &'a [SlotRequest],
}

#[derive(Deserialize)]
struct SlotsResponse {
    slots: Vec<SlotGrant>,
}

pub async fn request_upload_slots(
    api: Api<'_>,
    account_id: &str,
    slots: &[SlotRequest],
) -> Result<Vec<SlotGrant>, ApiError> {
    let resp: SlotsResponse = api
        .json(
            account_id,
            Call::post("/v1/attachments/upload-urls").json(&SlotsBody { slots }),
        )
        .await?;
    Ok(resp.slots)
}
