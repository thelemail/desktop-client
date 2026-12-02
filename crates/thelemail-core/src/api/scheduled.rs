use serde::Deserialize;

use super::wire::wire_enum;
use super::{Api, ApiError, Call};

wire_enum!(ScheduledKind {
    Internal => "internal",
    External => "external",
});

wire_enum!(ScheduledStatus {
    Pending => "pending",
    Releasing => "releasing",
    Cancelled => "cancelled",
    Released => "released",
    Failed => "failed",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledSend {
    pub id: String,
    pub kind: ScheduledKind,
    pub status: ScheduledStatus,
    pub scheduled_at: String,
    pub created_at: String,
    #[serde(default)]
    pub sent_message_id: Option<String>,
    #[serde(default)]
    pub encrypted_preview: Option<String>,
    #[serde(default)]
    pub preview_key_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CancelResponse {
    pub scheduled_send: ScheduledSend,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct ScheduledList {
    pub items: Vec<ScheduledSend>,
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<ScheduledList, ApiError> {
    api.json(account_id, Call::get("/v1/scheduled-sends")).await
}

pub async fn cancel(api: Api<'_>, account_id: &str, id: &str) -> Result<CancelResponse, ApiError> {
    let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    api.json(
        account_id,
        Call::delete(format!("/v1/scheduled-sends/{id}")),
    )
    .await
}
