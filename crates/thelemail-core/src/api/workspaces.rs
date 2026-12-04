use serde::{Deserialize, Serialize};

use super::billing::WorkspaceType;
use super::wire::{segment, wire_enum};
use super::{Api, ApiError, Call};

wire_enum!(MemberRole {
    Owner => "owner",
    Admin => "admin",
    Member => "member",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub owner_account_id: String,
    #[serde(rename = "type")]
    pub kind: WorkspaceType,
    #[serde(default)]
    pub catch_all_address_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub account_id: String,
    pub role: MemberRole,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub full_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CatchAll<'a> {
    address_id: Option<&'a str>,
}

#[derive(Deserialize)]
struct Members {
    #[serde(default)]
    members: Vec<Member>,
}

pub async fn mine(api: Api<'_>, account_id: &str) -> Result<Workspace, ApiError> {
    api.json(account_id, Call::get("/v1/me/workspace")).await
}

pub async fn members(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<Member>, ApiError> {
    let path = format!("/v1/workspaces/{}/members", segment(workspace_id));
    let list: Members = api.json(account_id, Call::get(path)).await?;
    Ok(list.members)
}

pub async fn my_role(api: Api<'_>, account_id: &str) -> Result<Option<MemberRole>, ApiError> {
    let workspace = mine(api, account_id).await?;
    if !matches!(
        workspace.kind,
        WorkspaceType::Family | WorkspaceType::Business
    ) {
        return Ok(None);
    }
    let members = members(api, account_id, &workspace.id).await?;
    Ok(members
        .into_iter()
        .find(|m| m.account_id == account_id)
        .map(|m| m.role))
}

pub async fn set_catch_all(
    api: Api<'_>,
    account_id: &str,
    address_id: Option<&str>,
) -> Result<Workspace, ApiError> {
    api.json(
        account_id,
        Call::put("/v1/me/workspace/catch-all").json(&CatchAll { address_id }),
    )
    .await
}
