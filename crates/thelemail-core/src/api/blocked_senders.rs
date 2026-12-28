use serde::{Deserialize, Serialize};

use super::wire::segment;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockedSender {
    pub id: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub sealed_label: Option<String>,
    #[serde(default)]
    pub needs_reindex: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListBody {
    #[serde(default)]
    blocked_senders: Vec<BlockedSender>,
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

pub async fn list(api: Api<'_>, account_id: &str) -> Result<Vec<BlockedSender>, ApiError> {
    let body: ListBody = api
        .json(account_id, Call::get("/v1/blocked-senders"))
        .await?;
    Ok(body.blocked_senders)
}

#[derive(Serialize)]
struct ReindexBody<'a> {
    address: &'a str,
}

pub async fn reindex(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    address: &str,
) -> Result<(), ApiError> {
    let path = format!("/v1/blocked-senders/{}/address", segment(id));
    api.empty(account_id, Call::put(path).json(&ReindexBody { address }))
        .await
}

pub async fn remove(api: Api<'_>, account_id: &str, id: &str) -> Result<(), ApiError> {
    let path = format!("/v1/blocked-senders/{}", segment(id));
    api.empty(account_id, Call::delete(path)).await
}
