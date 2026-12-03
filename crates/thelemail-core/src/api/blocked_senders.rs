use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedSender {
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub sealed_label: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddBody<'a> {
    address: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sealed_label: Option<&'a str>,
}

pub async fn add(
    api: Api<'_>,
    account_id: &str,
    address: &str,
    sealed_label: Option<&str>,
) -> Result<BlockedSender, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/blocked-senders").json(&AddBody {
            address,
            sealed_label,
        }),
    )
    .await
}
