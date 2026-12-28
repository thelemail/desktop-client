use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use thelemail_i18n::{ListType, format_list};
use thelemail_keystore::{CreateAliasKeyArgs, CreateAliasKeyRecipient, CreateAliasKeyResponse};

use super::model::{
    AddressContext, AddressKind, AddressRow, build_row, dedupe_addresses, plan_note,
    visible_shared_aliases,
};
use crate::account::store::Loaded;
use crate::api::addresses::{self, SharedAlias, WireAddress};
use crate::api::aliases::{self, MemberGrant, NewMembers, NewSharedAlias, NewWorkspaceAlias};
use crate::api::billing::PlanCode;
use crate::api::domains::{self, CustomDomain};
use crate::api::workspaces::{self, Member, MemberRole, Workspace};
use crate::api::{ApiError, register};
use crate::compose::identities::AccountAddress;
use crate::directory::{self, Outcome};
use crate::{Core, CoreEvent};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddressSettings {
    pub workspace: Option<Workspace>,
    pub members: Vec<Member>,
    pub members_loaded: bool,
    pub domains: Vec<CustomDomain>,
    pub platform_list: Vec<String>,
    pub platform_hosted: Vec<String>,
    pub workspace_addresses: Vec<AccountAddress>,
    pub workspace_aliases: Vec<SharedAlias>,
    pub workspace_error: Option<ApiError>,
}

impl AddressSettings {
    fn role(&self, account_id: &str) -> Option<&MemberRole> {
        self.members
            .iter()
            .find(|m| m.account_id == account_id)
            .map(|m| &m.role)
    }

    pub fn can_manage(&self, account_id: &str) -> bool {
        matches!(
            self.role(account_id),
            Some(MemberRole::Owner | MemberRole::Admin)
        )
    }

    pub fn is_owner(&self, account_id: &str) -> bool {
        self.workspace
            .as_ref()
            .is_some_and(|w| w.owner_account_id == account_id)
    }

    pub fn role_known(&self) -> bool {
        self.members_loaded || self.workspace.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nudge {
    Paid,
    Shared { domain: String },
}

#[derive(Debug, Clone)]
pub struct AddressView {
    pub account_id: String,
    pub manage: bool,
    pub owner: bool,
    pub role_known: bool,
    pub context: AddressContext,
    pub source: Vec<AccountAddress>,
    pub own: Vec<AccountAddress>,
    pub settings: AddressSettings,
    pub plan_code: Option<PlanCode>,
    pub can_add: bool,
    pub can_add_shared_domain_alias: bool,
    pub shared_slot_free: bool,
    pub note: Option<String>,
    pub nudge: Option<Nudge>,
}

impl AddressView {
    pub fn rows(&self) -> Vec<AddressRow> {
        self.source
            .iter()
            .map(|a| build_row(&self.context, a))
            .collect()
    }

    pub fn row(&self, address_id: &str) -> Option<AddressRow> {
        self.source
            .iter()
            .find(|a| a.id == address_id)
            .map(|a| build_row(&self.context, a))
    }

    pub fn alias(&self, alias_id: &str) -> Option<&SharedAlias> {
        self.context
            .shared_aliases
            .iter()
            .find(|a| a.id == alias_id)
    }

    pub fn domain(&self, domain_id: &str) -> Option<&CustomDomain> {
        self.settings.domains.iter().find(|d| d.id == domain_id)
    }

    pub fn is_platform(&self, domain: &str) -> bool {
        self.settings.platform_hosted.iter().any(|d| d == domain)
    }
}

pub fn view(
    core: &Core,
    account_id: &str,
    own: Vec<AccountAddress>,
    settings: AddressSettings,
) -> AddressView {
    let billing = core.account().billing(account_id).data().cloned();
    let full_name = core
        .account()
        .profile(account_id)
        .data()
        .map(|me| me.full_name.clone());
    let manage = settings.can_manage(account_id);
    let mine = core.addresses().my_shared_aliases(account_id);
    let mut context = AddressContext {
        account_id: Some(account_id.to_owned()),
        manage,
        members: settings.members.clone(),
        domains: settings.domains.clone(),
        platform_domains: settings.platform_hosted.clone(),
        shared_aliases: visible_shared_aliases(manage, &settings.workspace_aliases, &mine),
        full_name,
        delegations: HashMap::new(),
        forwardings: HashMap::new(),
    };
    let source = if manage {
        dedupe_addresses(&[&own, &settings.workspace_addresses])
    } else {
        dedupe_addresses(&[&own])
    };
    for address in &source {
        if let Some(list) = core.addresses().signing(account_id, &address.id) {
            context.delegations.insert(address.id.clone(), list);
        }
        if let Some(list) = core.addresses().forwarding(account_id, &address.id) {
            context.forwardings.insert(address.id.clone(), list);
        }
    }
    let shared_slot_domain = source
        .iter()
        .map(|a| build_row(&context, a))
        .find(|r| r.kind == AddressKind::Shared && settings.platform_hosted.contains(&r.domain))
        .map(|r| r.domain);
    let used = shared_slot_domain.is_some();
    let slot_domain = shared_slot_domain
        .unwrap_or_else(|| format_list(ListType::Disjunction, &settings.platform_list));
    let can_add_domains = billing.as_ref().is_some_and(|b| b.can_add_domains());
    let can_add_shared = billing
        .as_ref()
        .is_some_and(|b| b.can_add_shared_addresses());
    let can_add_shared_domain_alias = billing
        .as_ref()
        .is_some_and(|b| b.can_add_shared_domain_alias());
    let can_add_more = can_add_domains || !used;
    let plan_code = billing.and_then(|b| b.plan_code);
    let note = manage
        .then(|| plan_note(plan_code.as_ref(), used, &slot_domain))
        .flatten();
    let nudge = match (manage, can_add_shared, can_add_more) {
        (true, false, _) => Some(Nudge::Paid),
        (true, true, false) => Some(Nudge::Shared {
            domain: slot_domain,
        }),
        _ => None,
    };
    let shared_slot_free = can_add_shared_domain_alias
        && !settings
            .workspace_aliases
            .iter()
            .any(|a| a.custom_domain_id.as_deref().is_none_or(str::is_empty));
    AddressView {
        account_id: account_id.to_owned(),
        manage,
        owner: settings.is_owner(account_id),
        role_known: settings.role_known(),
        context,
        source,
        own,
        settings,
        plan_code,
        can_add: manage && can_add_shared && can_add_more,
        can_add_shared_domain_alias,
        shared_slot_free,
        note,
        nudge,
    }
}

pub fn current_view(core: &Core, account_id: &str) -> Option<AddressView> {
    let own = core.addresses().get(account_id).data().cloned()?;
    let settings = core.addresses().settings(account_id).data().cloned()?;
    Some(view(core, account_id, own, settings))
}

fn normalized(list: Vec<String>) -> Vec<String> {
    list.into_iter()
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
        .collect()
}

pub(crate) fn account_address(a: WireAddress) -> AccountAddress {
    AccountAddress {
        id: a.id,
        account_id: a.account_id,
        email: a.email,
        local_part: a.local_part,
        custom_domain_id: a.custom_domain_id,
        name: a.name,
        shared: a.shared,
        is_primary: a.is_primary,
        shared_alias_id: a.shared_alias_id,
        suspended: a.suspended,
    }
}

async fn fetch(core: &Arc<Core>, account_id: &str) -> Result<AddressSettings, ApiError> {
    let api = core.api();
    let workspace = workspaces::mine(api, account_id).await?;
    let mut out = AddressSettings::default();
    if let Ok(platform) = register::platform_domains(api).await {
        out.platform_list = normalized(platform.domains);
        out.platform_hosted = normalized(platform.hosted);
    }
    let id = workspace.id.clone();
    if let Ok(members) = workspaces::members(api, account_id, &id).await {
        out.members = members;
        out.members_loaded = true;
    }
    out.domains = domains::list(api, account_id, &id)
        .await
        .unwrap_or_default();
    if out.can_manage(account_id) {
        let (listed, shared) = tokio::join!(
            aliases::workspace_aliases(api, account_id, &id),
            aliases::shared_aliases(api, account_id, &id),
        );
        match (listed, shared) {
            (Ok(listed), Ok(shared)) => {
                out.workspace_addresses = listed.into_iter().map(account_address).collect();
                out.workspace_aliases = shared;
            }
            (Err(err), _) | (_, Err(err)) => out.workspace_error = Some(err),
        }
    }
    out.workspace = Some(workspace);
    Ok(out)
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .addresses()
        .settings
        .load(account_id, || fetch(core, account_id))
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        changed(core, account_id);
    }
}

fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::AddressesChanged {
        account_id: account_id.to_owned(),
    });
}

pub async fn refresh(core: &Arc<Core>, account_id: &str) {
    tokio::join!(super::load(core, account_id), load(core, account_id));
}

fn workspace_id(core: &Core, account_id: &str) -> Option<String> {
    core.addresses()
        .settings(account_id)
        .data()
        .and_then(|s| s.workspace.as_ref().map(|w| w.id.clone()))
}

pub async fn rename(
    core: &Arc<Core>,
    account_id: &str,
    row: &AddressRow,
    name: &str,
) -> Result<(), ApiError> {
    let name = name.trim();
    match (&row.shared_alias_id, workspace_id(core, account_id)) {
        (Some(alias), Some(ws)) if row.kind == AddressKind::Shared => {
            aliases::rename_shared_alias(core.api(), account_id, &ws, alias, name).await?;
        }
        _ => {
            let name = (!name.is_empty()).then_some(name);
            addresses::rename(core.api(), account_id, &row.id, name).await?;
        }
    }
    refresh(core, account_id).await;
    Ok(())
}

pub async fn make_primary(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
) -> Result<(), ApiError> {
    addresses::make_primary(core.api(), account_id, address_id).await?;
    refresh(core, account_id).await;
    Ok(())
}

pub async fn remove(core: &Arc<Core>, account_id: &str, row: &AddressRow) -> Result<(), ApiError> {
    let ws = workspace_id(core, account_id);
    match (&row.shared_alias_id, ws) {
        (Some(alias), Some(ws)) if row.kind == AddressKind::Shared => {
            aliases::delete_shared_alias(core.api(), account_id, &ws, alias).await?;
        }
        (_, Some(ws)) if !row.is_mine => {
            aliases::delete_workspace_alias(core.api(), account_id, &ws, &row.id).await?;
        }
        _ => addresses::remove(core.api(), account_id, &row.id).await?,
    }
    refresh(core, account_id).await;
    Ok(())
}

pub async fn set_catch_all(
    core: &Arc<Core>,
    account_id: &str,
    address_id: Option<&str>,
) -> Result<(), ApiError> {
    let workspace = workspaces::set_catch_all(core.api(), account_id, address_id).await?;
    if core.addresses().settings.update(account_id, |s| {
        s.workspace = Some(workspace);
    }) {
        changed(core, account_id);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub account_id: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasDomain {
    Custom { id: String, domain: String },
    Platform { domain: String },
}

impl AliasDomain {
    pub fn name(&self) -> &str {
        match self {
            Self::Custom { domain, .. } | Self::Platform { domain } => domain,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasStep {
    Verifying(String),
    Checking,
    CreatingKey,
    Saving,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AliasError {
    #[error("no people")]
    NoPeople,
    #[error("no workspace")]
    NoWorkspace,
    #[error("address taken")]
    Taken,
    #[error("member key not verified: {0}")]
    Verification(String),
    #[error("vault locked")]
    Locked,
    #[error("key changes are paused")]
    Paused,
    #[error("key not created")]
    Key,
    #[error(transparent)]
    Api(#[from] ApiError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasCreated {
    pub email: String,
    pub classic_until_all_post_quantum: bool,
}

async fn member_key(
    core: &Arc<Core>,
    account_id: &str,
    person: &Person,
) -> Result<String, AliasError> {
    let address = person.email.trim().to_lowercase();
    match directory::recipient(core, account_id, &address, None).await {
        Outcome::Verified(found) => {
            let statement = &found.verification.statement;
            if statement.account_id != person.account_id {
                return Err(AliasError::Verification("address_mismatch".into()));
            }
            Ok(found.verification.public_key_armored)
        }
        Outcome::Refused(refusal) => {
            Err(AliasError::Verification(refusal.code.as_str().to_owned()))
        }
        Outcome::NotFound => Err(AliasError::Verification("not_found".into())),
        Outcome::Unreachable(directory::Unreachable::Locked) => Err(AliasError::Locked),
        Outcome::Unreachable(directory::Unreachable::Api(err)) => Err(AliasError::Api(err)),
        Outcome::Unreachable(_) => Err(AliasError::Verification("unreachable".into())),
    }
}

struct Keyed {
    public_key_armored: String,
    members: Vec<MemberGrant>,
    classic: bool,
}

async fn verified(
    core: &Arc<Core>,
    account_id: &str,
    people: &[Person],
    progress: &(dyn Fn(AliasStep) + Send + Sync),
) -> Result<Vec<CreateAliasKeyRecipient>, AliasError> {
    let mut recipients = Vec::with_capacity(people.len());
    for person in people {
        progress(AliasStep::Verifying(person.email.clone()));
        recipients.push(CreateAliasKeyRecipient {
            account_id: person.account_id.clone(),
            public_key_armored: member_key(core, account_id, person).await?,
        });
    }
    Ok(recipients)
}

async fn alias_key(
    core: &Arc<Core>,
    account_id: &str,
    email: &str,
    display_name: &str,
    recipients: Vec<CreateAliasKeyRecipient>,
    progress: &(dyn Fn(AliasStep) + Send + Sync),
) -> Result<Keyed, AliasError> {
    crate::policy::allow_key_change(core)
        .await
        .map_err(|_| AliasError::Paused)?;
    progress(AliasStep::CreatingKey);
    let args = CreateAliasKeyArgs {
        account_id: account_id.to_owned(),
        email: email.to_owned(),
        display_name: display_name.to_owned(),
        recipients,
    };
    let c = core.clone();
    let created = tokio::task::spawn_blocking(move || crate::keystore::create_alias_key(&c, args))
        .await
        .map_err(|_| AliasError::Key)?;
    match created {
        CreateAliasKeyResponse::Ok {
            public_key_armored,
            grants,
            classic_until_all_post_quantum,
            ..
        } => Ok(Keyed {
            public_key_armored,
            members: grants
                .into_iter()
                .map(|g| MemberGrant {
                    account_id: g.account_id,
                    member_key_fingerprint: STANDARD
                        .encode(hex::decode(&g.member_key_fingerprint_hex).unwrap_or_default()),
                    wrapped_private_key: STANDARD.encode(g.wrapped_private_key_armored),
                })
                .collect(),
            classic: classic_until_all_post_quantum,
        }),
        CreateAliasKeyResponse::Err { code: "locked", .. } => Err(AliasError::Locked),
        CreateAliasKeyResponse::Err { .. } => Err(AliasError::Key),
    }
}

async fn settle(core: &Arc<Core>, account_id: &str) {
    refresh(core, account_id).await;
    let _ = crate::send::keys::load_alias_keys(core, account_id).await;
}

pub async fn create_shared_alias(
    core: &Arc<Core>,
    account_id: &str,
    name: &str,
    local_part: &str,
    domain: &AliasDomain,
    people: &[Person],
    progress: &(dyn Fn(AliasStep) + Send + Sync),
) -> Result<AliasCreated, AliasError> {
    if people.is_empty() {
        return Err(AliasError::NoPeople);
    }
    let ws = workspace_id(core, account_id).ok_or(AliasError::NoWorkspace)?;
    let local_part = local_part.trim().to_lowercase();
    let name = name.trim();
    let email = format!("{local_part}@{}", domain.name());
    let recipients = verified(core, account_id, people, progress).await?;
    if matches!(domain, AliasDomain::Platform { .. }) {
        progress(AliasStep::Checking);
        if !register::address_available(core.api(), &local_part, None).await? {
            return Err(AliasError::Taken);
        }
    }
    let keyed = alias_key(core, account_id, &email, name, recipients, progress).await?;
    progress(AliasStep::Saving);
    let (custom_domain_id, platform) = match domain {
        AliasDomain::Custom { id, .. } => (Some(id.clone()), None),
        AliasDomain::Platform { domain } => (None, Some(domain.clone())),
    };
    let input = NewSharedAlias {
        custom_domain_id,
        domain: platform,
        local_part,
        name: name.to_owned(),
        alias_public_key_armored: keyed.public_key_armored,
        members: keyed.members,
    };
    let created = aliases::create_shared_alias(core.api(), account_id, &ws, &input).await?;
    settle(core, account_id).await;
    Ok(AliasCreated {
        email: created.email,
        classic_until_all_post_quantum: keyed.classic,
    })
}

pub async fn change_people(
    core: &Arc<Core>,
    account_id: &str,
    alias: &SharedAlias,
    people: &[Person],
    progress: &(dyn Fn(AliasStep) + Send + Sync),
) -> Result<AliasCreated, AliasError> {
    if people.is_empty() {
        return Err(AliasError::NoPeople);
    }
    let ws = workspace_id(core, account_id).ok_or(AliasError::NoWorkspace)?;
    let recipients = verified(core, account_id, people, progress).await?;
    let keyed = alias_key(
        core,
        account_id,
        &alias.email,
        &alias.name,
        recipients,
        progress,
    )
    .await?;
    progress(AliasStep::Saving);
    let input = NewMembers {
        alias_public_key_armored: keyed.public_key_armored,
        members: keyed.members,
    };
    let rotated =
        aliases::rotate_shared_alias(core.api(), account_id, &ws, &alias.id, &input).await?;
    settle(core, account_id).await;
    Ok(AliasCreated {
        email: rotated.email,
        classic_until_all_post_quantum: keyed.classic,
    })
}

pub async fn create_personal_alias(
    core: &Arc<Core>,
    account_id: &str,
    name: &str,
    local_part: &str,
    domain_id: &str,
    assignee: &str,
) -> Result<AliasCreated, AliasError> {
    let ws = workspace_id(core, account_id).ok_or(AliasError::NoWorkspace)?;
    let name = name.trim();
    let input = NewWorkspaceAlias {
        custom_domain_id: domain_id.to_owned(),
        local_part: local_part.trim().to_lowercase(),
        assignee_account_id: assignee.to_owned(),
        name: (!name.is_empty()).then(|| name.to_owned()),
    };
    let created = aliases::create_workspace_alias(core.api(), account_id, &ws, &input).await?;
    refresh(core, account_id).await;
    Ok(AliasCreated {
        email: created.email,
        classic_until_all_post_quantum: false,
    })
}

#[cfg(test)]
mod tests;
