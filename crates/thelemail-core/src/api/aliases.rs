use serde::{Deserialize, Serialize};

use super::addresses::{AddressList, SharedAlias, SharedList, WireAddress};
use super::wire::segment;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberGrant {
    pub account_id: String,
    pub member_key_fingerprint: String,
    pub wrapped_private_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSharedAlias {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_domain_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    pub local_part: String,
    pub name: String,
    pub alias_public_key_armored: String,
    pub members: Vec<MemberGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMembers {
    pub alias_public_key_armored: String,
    pub members: Vec<MemberGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewWorkspaceAlias {
    pub custom_domain_id: String,
    pub local_part: String,
    pub assignee_account_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    keys: Vec<AliasKeyGrant>,
}

#[derive(Serialize)]
struct Rename<'a> {
    name: &'a str,
}

fn workspace_path(workspace_id: &str, rest: &str) -> String {
    format!("/v1/workspaces/{}/{rest}", segment(workspace_id))
}

pub async fn list_keys(api: Api<'_>, account_id: &str) -> Result<Vec<AliasKeyGrant>, ApiError> {
    let list: List = api.json(account_id, Call::get("/v1/me/alias-keys")).await?;
    Ok(list.keys)
}

pub async fn workspace_aliases(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<WireAddress>, ApiError> {
    let list: AddressList = api
        .json(
            account_id,
            Call::get(workspace_path(workspace_id, "aliases")),
        )
        .await?;
    Ok(list.addresses)
}

pub async fn create_workspace_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    input: &NewWorkspaceAlias,
) -> Result<WireAddress, ApiError> {
    api.json(
        account_id,
        Call::post(workspace_path(workspace_id, "aliases")).json(input),
    )
    .await
}

pub async fn delete_workspace_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    address_id: &str,
) -> Result<(), ApiError> {
    let rest = format!("aliases/{}", segment(address_id));
    api.empty(
        account_id,
        Call::delete(workspace_path(workspace_id, &rest)),
    )
    .await
}

pub async fn shared_aliases(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<SharedAlias>, ApiError> {
    let list: SharedList = api
        .json(
            account_id,
            Call::get(workspace_path(workspace_id, "shared-aliases")),
        )
        .await?;
    Ok(list.shared_aliases)
}

pub async fn create_shared_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    input: &NewSharedAlias,
) -> Result<SharedAlias, ApiError> {
    api.json(
        account_id,
        Call::post(workspace_path(workspace_id, "shared-aliases")).json(input),
    )
    .await
}

pub async fn rename_shared_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    alias_id: &str,
    name: &str,
) -> Result<SharedAlias, ApiError> {
    let rest = format!("shared-aliases/{}", segment(alias_id));
    api.json(
        account_id,
        Call::patch(workspace_path(workspace_id, &rest)).json(&Rename { name }),
    )
    .await
}

pub async fn rotate_shared_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    alias_id: &str,
    input: &NewMembers,
) -> Result<SharedAlias, ApiError> {
    let rest = format!("shared-aliases/{}/members", segment(alias_id));
    api.json(
        account_id,
        Call::put(workspace_path(workspace_id, &rest)).json(input),
    )
    .await
}

pub async fn delete_shared_alias(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    alias_id: &str,
) -> Result<(), ApiError> {
    let rest = format!("shared-aliases/{}", segment(alias_id));
    api.empty(
        account_id,
        Call::delete(workspace_path(workspace_id, &rest)),
    )
    .await
}
