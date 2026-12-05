pub mod rules;

use std::sync::Arc;

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::billing::WorkspaceType;
use crate::api::workspaces::{self, DomainInvite, Invite, Issued, Member, MemberRole, Workspace};
use crate::api::{ApiError, register};
use crate::{Core, CoreEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    pub workspace: Workspace,
    pub members: Vec<Member>,
    pub invites: Vec<Invite>,
    pub hosted: Vec<String>,
    pub default_domain: String,
}

#[derive(Default)]
pub struct Members {
    store: Store<Membership>,
}

impl Members {
    pub fn get(&self, account_id: &str) -> Resource<Membership, ApiError> {
        self.store.get(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
    }
}

fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::MembersChanged {
        account_id: account_id.to_owned(),
    });
}

async fn fetch(core: &Arc<Core>, account_id: &str) -> Result<Membership, ApiError> {
    let api = core.api();
    let (workspace, platform) = tokio::join!(
        workspaces::mine(api, account_id),
        register::platform_domains(api)
    );
    let workspace = workspace?;
    let members = workspaces::members(api, account_id, &workspace.id).await?;
    let platform = platform.ok();
    let default_domain = platform
        .as_ref()
        .and_then(|p| p.default.clone())
        .unwrap_or_default();
    let mut membership = Membership {
        workspace,
        members,
        invites: Vec::new(),
        hosted: platform
            .map(|p| {
                p.hosted
                    .into_iter()
                    .map(|d| d.trim().to_lowercase())
                    .filter(|d| !d.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        default_domain,
    };
    let invitable = matches!(
        membership.workspace.kind,
        WorkspaceType::Family | WorkspaceType::Business
    );
    if invitable && membership.can_manage(account_id) {
        membership.invites = workspaces::invites(api, account_id, &membership.workspace.id).await?;
    }
    Ok(membership)
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .members()
        .store
        .load(account_id, || fetch(core, account_id))
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        changed(core, account_id);
    }
}

async fn reload_workspace(core: &Arc<Core>, account_id: &str) {
    tokio::join!(
        load(core, account_id),
        crate::account::load_billing(core, account_id),
        crate::addresses::manage::refresh(core, account_id),
    );
}

fn workspace_id(core: &Core, account_id: &str) -> Result<String, ApiError> {
    core.members()
        .store
        .data(account_id)
        .map(|m| m.workspace.id)
        .ok_or(ApiError::Request)
}

fn edit(core: &Core, account_id: &str, f: impl FnOnce(&mut Membership)) {
    if core.members().store.update(account_id, f) {
        changed(core, account_id);
    }
}

pub async fn invite(
    core: &Arc<Core>,
    account_id: &str,
    input: &DomainInvite<'_>,
) -> Result<Issued, ApiError> {
    let id = workspace_id(core, account_id)?;
    let issued = workspaces::invite(core.api(), account_id, &id, input).await?;
    let invite = issued.invite.clone();
    edit(core, account_id, |m| m.invites.insert(0, invite));
    Ok(issued)
}

pub async fn invite_to_family(
    core: &Arc<Core>,
    account_id: &str,
    email: &str,
) -> Result<Issued, ApiError> {
    let id = workspace_id(core, account_id)?;
    let issued = workspaces::invite_to_family(core.api(), account_id, &id, email).await?;
    let invite = issued.invite.clone();
    edit(core, account_id, |m| m.invites.insert(0, invite));
    Ok(issued)
}

pub async fn resend(
    core: &Arc<Core>,
    account_id: &str,
    invite_id: &str,
) -> Result<Issued, ApiError> {
    let issued = workspaces::resend_invite(core.api(), account_id, invite_id).await?;
    let invite = issued.invite.clone();
    edit(core, account_id, |m| {
        if let Some(slot) = m.invites.iter_mut().find(|i| i.id == invite.id) {
            *slot = invite;
        }
    });
    Ok(issued)
}

pub async fn revoke(core: &Arc<Core>, account_id: &str, invite_id: &str) -> Result<(), ApiError> {
    workspaces::revoke_invite(core.api(), account_id, invite_id).await?;
    edit(core, account_id, |m| {
        m.invites.retain(|i| i.id != invite_id)
    });
    Ok(())
}

pub async fn set_role(
    core: &Arc<Core>,
    account_id: &str,
    member_id: &str,
    role: &MemberRole,
) -> Result<(), ApiError> {
    let id = workspace_id(core, account_id)?;
    let updated = workspaces::set_role(core.api(), account_id, &id, member_id, role).await?;
    edit(core, account_id, |m| {
        if let Some(slot) = m.members.iter_mut().find(|x| x.account_id == member_id) {
            slot.role = updated.role;
        }
    });
    Ok(())
}

pub async fn remove(core: &Arc<Core>, account_id: &str, member_id: &str) -> Result<(), ApiError> {
    let id = workspace_id(core, account_id)?;
    workspaces::remove_member(core.api(), account_id, &id, member_id).await?;
    edit(core, account_id, |m| {
        m.members.retain(|x| x.account_id != member_id);
    });
    reload_workspace(core, account_id).await;
    Ok(())
}

pub async fn start_family(core: &Arc<Core>, account_id: &str, name: &str) -> Result<(), ApiError> {
    workspaces::start_family(core.api(), account_id, name).await?;
    reload_workspace(core, account_id).await;
    Ok(())
}

pub async fn accept_invite(
    core: &Arc<Core>,
    account_id: &str,
    token: &str,
) -> Result<(), ApiError> {
    workspaces::accept_invite(core.api(), account_id, token).await?;
    reload_workspace(core, account_id).await;
    Ok(())
}

pub async fn leave(core: &Arc<Core>, account_id: &str) -> Result<(), ApiError> {
    workspaces::leave(core.api(), account_id).await?;
    reload_workspace(core, account_id).await;
    Ok(())
}

#[cfg(test)]
mod tests;
