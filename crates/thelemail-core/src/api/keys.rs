use serde::{Deserialize, Serialize};

use super::wire::segment;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct CryptoState {
    #[serde(default)]
    history: HistoryPage,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateKey<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a str>,
    public_key_armored: &'a str,
    encrypted_private_key: &'a str,
}

pub async fn history_page(
    api: Api<'_>,
    account_id: &str,
    scope: &str,
    cursor: Option<&str>,
) -> Result<HistoryPage, ApiError> {
    let mut path = format!("/v1/me/crypto-state?limit=128&keyScope={}", segment(scope));
    if let Some(cursor) = cursor {
        path.push_str("&cursor=");
        path.push_str(&segment(cursor));
    }
    let state: CryptoState = api.json(account_id, Call::get(path)).await?;
    Ok(state.history)
}

pub async fn history(api: Api<'_>, account_id: &str, scope: &str) -> Result<Vec<String>, ApiError> {
    let mut page = history_page(api, account_id, scope, None).await?;
    let mut events = std::mem::take(&mut page.events);
    while let Some(cursor) = page.next_cursor.take() {
        page = history_page(api, account_id, scope, Some(&cursor)).await?;
        events.append(&mut page.events);
    }
    Ok(events)
}

pub async fn update(
    api: Api<'_>,
    account_id: &str,
    scope: &str,
    public_key_armored: &str,
    encrypted_private_key: &str,
) -> Result<(), ApiError> {
    let body = UpdateKey {
        scope: (scope != "external").then_some(scope),
        public_key_armored,
        encrypted_private_key,
    };
    api.empty(account_id, Call::put("/v1/me/keys").json(&body))
        .await
}
