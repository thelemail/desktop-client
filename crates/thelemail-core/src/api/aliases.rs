use serde::Deserialize;

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasKeyGrant {
    pub alias_id: String,
    #[serde(default)]
    pub alias_account_id: String,
    #[serde(default)]
    pub address_id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
    pub key_version: i64,
    pub alias_key_fingerprint: String,
    pub alias_public_key_armored: String,
    pub wrapped_private_key: String,
    #[serde(default)]
    pub is_current: bool,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    keys: Vec<AliasKeyGrant>,
}

pub async fn list_keys(api: Api<'_>, account_id: &str) -> Result<Vec<AliasKeyGrant>, ApiError> {
    let list: List = api.json(account_id, Call::get("/v1/me/alias-keys")).await?;
    Ok(list.keys)
}
