use serde::{Deserialize, Serialize};

use super::wire::segment;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireAddress {
    pub id: String,
    #[serde(default)]
    pub account_id: String,
    pub email: String,
    #[serde(default)]
    pub local_part: String,
    #[serde(default)]
    pub custom_domain_id: Option<String>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedAlias {
    pub id: String,
    #[serde(default)]
    pub workspace_id: String,
    pub address_id: String,
    #[serde(default)]
    pub custom_domain_id: Option<String>,
    pub email: String,
    #[serde(default)]
    pub local_part: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub key_version: i64,
    #[serde(default)]
    pub member_count: i64,
    #[serde(default)]
    pub rotation_required: bool,
    #[serde(default)]
    pub suspended: bool,
    #[serde(default)]
    pub members: Vec<AliasMember>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AliasMember {
    pub account_id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub can_send: bool,
}

#[derive(Deserialize)]
pub(super) struct AddressList {
    #[serde(default)]
    pub(super) addresses: Vec<WireAddress>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SharedList {
    #[serde(default)]
    pub(super) shared_aliases: Vec<SharedAlias>,
}

#[derive(Serialize)]
struct Rename<'a> {
    name: Option<&'a str>,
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

pub async fn rename(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    name: Option<&str>,
) -> Result<WireAddress, ApiError> {
    let path = format!("/v1/me/addresses/{}", segment(address_id));
    api.json(account_id, Call::patch(path).json(&Rename { name }))
        .await
}

pub async fn make_primary(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
) -> Result<WireAddress, ApiError> {
    let path = format!("/v1/me/addresses/{}/primary", segment(address_id));
    api.json(account_id, Call::post(path)).await
}

pub async fn remove(api: Api<'_>, account_id: &str, address_id: &str) -> Result<(), ApiError> {
    let path = format!("/v1/me/addresses/{}", segment(address_id));
    api.empty(account_id, Call::delete(path)).await
}
