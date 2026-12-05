use serde::{Deserialize, Serialize};

use super::billing::WorkspaceType;
use super::wire::{segment, wire_enum};
use super::{Api, ApiError, Call};

wire_enum!(MemberRole {
    Owner => "owner",
    Admin => "admin",
    Member => "member",
});

wire_enum!(InviteKind {
    Provision => "provision",
    Join => "join",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub owner_account_id: String,
    #[serde(rename = "type")]
    pub kind: WorkspaceType,
    #[serde(default)]
    pub name: String,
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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub id: String,
    pub kind: InviteKind,
    pub email: String,
    pub role: MemberRole,
    #[serde(default)]
    pub custom_domain_id: Option<String>,
    #[serde(default)]
    pub deliver_to: Option<String>,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Issued {
    pub invite: Invite,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainInvite<'a> {
    pub custom_domain_id: &'a str,
    pub local_part: &'a str,
    pub role: &'a MemberRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deliver_to: Option<&'a str>,
}

#[derive(Serialize)]
struct FamilyInvite<'a> {
    email: &'a str,
}

#[derive(Serialize)]
struct RoleChange<'a> {
    role: &'a MemberRole,
}

#[derive(Serialize)]
struct FamilyStart<'a> {
    #[serde(rename = "type")]
    kind: &'a WorkspaceType,
    name: &'a str,
}

#[derive(Deserialize)]
struct Invites {
    #[serde(default)]
    invites: Vec<Invite>,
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

pub async fn invites(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<Invite>, ApiError> {
    let path = format!("/v1/workspaces/{}/invites", segment(workspace_id));
    let list: Invites = api.json(account_id, Call::get(path)).await?;
    Ok(list.invites)
}

pub async fn invite(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    input: &DomainInvite<'_>,
) -> Result<Issued, ApiError> {
    let path = format!("/v1/workspaces/{}/invites", segment(workspace_id));
    api.json(account_id, Call::post(path).json(input)).await
}

pub async fn invite_to_family(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    email: &str,
) -> Result<Issued, ApiError> {
    let path = format!("/v1/workspaces/{}/family-invites", segment(workspace_id));
    api.json(account_id, Call::post(path).json(&FamilyInvite { email }))
        .await
}

pub async fn resend_invite(
    api: Api<'_>,
    account_id: &str,
    invite_id: &str,
) -> Result<Issued, ApiError> {
    let path = format!("/v1/workspace-invites/{}/resend", segment(invite_id));
    api.json(account_id, Call::post(path)).await
}

pub async fn revoke_invite(
    api: Api<'_>,
    account_id: &str,
    invite_id: &str,
) -> Result<(), ApiError> {
    let path = format!("/v1/workspace-invites/{}", segment(invite_id));
    api.empty(account_id, Call::delete(path)).await
}

fn member_path(workspace_id: &str, member_id: &str) -> String {
    format!(
        "/v1/workspaces/{}/members/{}",
        segment(workspace_id),
        segment(member_id)
    )
}

pub async fn set_role(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    member_id: &str,
    role: &MemberRole,
) -> Result<Member, ApiError> {
    let call = Call::patch(member_path(workspace_id, member_id)).json(&RoleChange { role });
    api.json(account_id, call).await
}

pub async fn remove_member(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    member_id: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::delete(member_path(workspace_id, member_id)),
    )
    .await
}

pub async fn start_family(
    api: Api<'_>,
    account_id: &str,
    name: &str,
) -> Result<Workspace, ApiError> {
    let body = FamilyStart {
        kind: &WorkspaceType::Family,
        name,
    };
    api.json(account_id, Call::patch("/v1/me/workspace").json(&body))
        .await
}

pub async fn leave(api: Api<'_>, account_id: &str) -> Result<Workspace, ApiError> {
    api.json(account_id, Call::post("/v1/me/workspace/leave"))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitePreview {
    pub kind: InviteKind,
    pub workspace_name: String,
    pub workspace_type: WorkspaceType,
    #[serde(default)]
    pub inviter_display_name: String,
    pub invitee_email: String,
    #[serde(default)]
    pub custom_domain_name: Option<String>,
    pub role: MemberRole,
    pub expires_at: String,
}

#[derive(Serialize)]
struct InviteToken<'a> {
    token: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteRegistration<'a> {
    pub token: &'a str,
    pub email: &'a str,
    pub full_name: &'a str,
    pub registration_id: &'a str,
    pub opaque_record: &'a str,
    pub wrapped_master_key: &'a str,
    pub master_key_id: &'a str,
    pub opaque_params_version: i64,
    pub public_key: &'a str,
    pub encrypted_private_key: &'a str,
}

pub async fn preview_invite(api: Api<'_>, token: &str) -> Result<InvitePreview, ApiError> {
    let path = format!("/v1/workspace-invites/preview?token={}", segment(token));
    api.public(Call::get(path)).await
}

pub async fn accept_invite(api: Api<'_>, account_id: &str, token: &str) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::post("/v1/workspace-invites/accept").json(&InviteToken { token }),
    )
    .await
}

pub async fn register_from_invite(
    api: Api<'_>,
    request: &InviteRegistration<'_>,
) -> Result<(), ApiError> {
    api.public_empty(Call::post("/v1/workspace-invites/register-and-accept").json(request))
        .await
}
