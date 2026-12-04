use serde::Deserialize;

use super::billing::WorkspaceType;
use super::wire::wire_enum;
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
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub account_id: String,
    pub role: MemberRole,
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
    let path = format!(
        "/v1/workspaces/{}/members",
        url::form_urlencoded::byte_serialize(workspace_id.as_bytes()).collect::<String>()
    );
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
