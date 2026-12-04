use serde::Deserialize;

use super::{Api, ApiError, Call};

pub const PAGE: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub id: String,
    pub action: String,
    pub client: String,
    pub occurred_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    #[serde(default)]
    pub events: Vec<Event>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

pub async fn list(api: Api<'_>, account_id: &str, cursor: Option<&str>) -> Result<Page, ApiError> {
    let mut path = format!("/v1/auth/security-events?limit={PAGE}");
    if let Some(cursor) = cursor {
        path.push_str("&cursor=");
        path.extend(url::form_urlencoded::byte_serialize(cursor.as_bytes()));
    }
    api.json(account_id, Call::get(path)).await
}
