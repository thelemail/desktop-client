use serde::Deserialize;

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAddress {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub is_primary: bool,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub shared_alias_id: Option<String>,
    #[serde(default)]
    pub suspended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedAlias {
    pub id: String,
    pub address_id: String,
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub suspended: bool,
    #[serde(default)]
    pub members: Vec<AliasMember>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasMember {
    pub account_id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub full_name: String,
}

#[derive(Deserialize)]
struct AddressList {
    #[serde(default)]
    addresses: Vec<WireAddress>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedList {
    #[serde(default)]
    shared_aliases: Vec<SharedAlias>,
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<Vec<WireAddress>, ApiError> {
    let list: AddressList = api.json(account_id, Call::get("/v1/me/addresses")).await?;
    Ok(list.addresses)
}

pub async fn list_shared(api: Api<'_>, account_id: &str) -> Result<Vec<SharedAlias>, ApiError> {
    let list: SharedList = api
        .json(account_id, Call::get("/v1/me/shared-aliases"))
        .await?;
    Ok(list.shared_aliases)
}
