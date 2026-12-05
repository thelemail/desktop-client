use thelemail_i18n::{ListType, format_list, m};

use super::Membership;
use crate::account::plans::InviteMode;
use crate::api::billing::WorkspaceType;
use crate::api::domains::CustomDomain;
use crate::api::workspaces::{Invite, InviteKind, Member, MemberRole};
use crate::api::{ApiError, ErrorCode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Promote,
    Demote,
    Remove,
    Revoke,
    Resend,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rights {
    pub revoke: bool,
    pub resend: bool,
    pub promote: bool,
    pub demote: bool,
    pub remove: bool,
}

impl Rights {
    pub fn any(self) -> bool {
        self.revoke || self.resend || self.promote || self.demote || self.remove
    }
}

impl Membership {
    pub fn me(&self, account_id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.account_id == account_id)
    }

    pub fn can_manage(&self, account_id: &str) -> bool {
        matches!(
            self.me(account_id).map(|m| &m.role),
            Some(MemberRole::Owner | MemberRole::Admin)
        )
    }

    pub fn is_owner(&self, account_id: &str) -> bool {
        self.workspace.owner_account_id == account_id
    }

    pub fn seats_used(&self) -> u32 {
        u32::try_from(self.members.len() + self.invites.len()).unwrap_or(u32::MAX)
    }

    pub fn member_rights(&self, caller: &str, member: &Member) -> Rights {
        let manage = self.can_manage(caller);
        let roles = self.is_owner(caller);
        let other = member.role != MemberRole::Owner && member.account_id != caller;
        Rights {
            promote: roles && other && member.role == MemberRole::Member,
            demote: roles && other && member.role == MemberRole::Admin,
            remove: manage && other,
            ..Rights::default()
        }
    }

    pub fn invite_rights(&self, caller: &str, invite: &Invite, domains: &[CustomDomain]) -> Rights {
        Rights {
            revoke: self.can_manage(caller),
            resend: can_resend(invite, domains),
            ..Rights::default()
        }
    }

    pub fn can_leave(&self, caller: &str, free_family: bool) -> bool {
        free_family && self.me(caller).is_some_and(|m| m.role != MemberRole::Owner)
    }

    pub fn deletion_blocked(&self, caller: &str) -> bool {
        self.is_owner(caller) && self.members.len() > 1
    }

    pub fn may_invite(&self, caller: &str, mode: InviteMode, usable_domains: usize) -> bool {
        if mode == InviteMode::None || !self.can_manage(caller) {
            return false;
        }
        if !matches!(
            self.workspace.kind,
            WorkspaceType::Family | WorkspaceType::Business
        ) {
            return false;
        }
        mode != InviteMode::Domain || usable_domains > 0
    }

    pub fn is_platform_address(&self, email: &str) -> bool {
        email
            .rsplit_once('@')
            .is_some_and(|(_, domain)| self.hosted.iter().any(|h| h == domain))
    }

    pub fn hosted_display(&self) -> String {
        format_list(ListType::Disjunction, &self.hosted)
    }

    pub fn family_invite_problem(&self, value: &str, own_email: &str) -> Option<String> {
        let email = value.trim().to_lowercase();
        if email.is_empty() {
            return None;
        }
        if !looks_like_email(&email) {
            return Some(m::settings_ceremony_family_invite_err_full_address(
                &self.default_domain,
            ));
        }
        if !self.hosted.is_empty() && !self.is_platform_address(&email) {
            return Some(m::settings_ceremony_family_invite_err_shared_only(
                self.hosted_display(),
            ));
        }
        if !own_email.is_empty() && email == own_email.to_lowercase() {
            return Some(m::settings_ceremony_family_invite_err_own().to_owned());
        }
        if self.members.iter().any(|m| m.email.to_lowercase() == email) {
            return Some(m::settings_ceremony_family_invite_err_member(&email));
        }
        if self.invites.iter().any(|i| i.email.to_lowercase() == email) {
            return Some(m::settings_ceremony_family_invite_err_invited(&email));
        }
        None
    }

    pub fn taken(&self, address: &str) -> bool {
        let address = address.to_lowercase();
        self.members
            .iter()
            .any(|m| m.email.to_lowercase() == address)
            || self
                .invites
                .iter()
                .any(|i| i.email.to_lowercase() == address)
    }
}

pub fn has_room(kind: &WorkspaceType, used: u32, total: Option<u32>) -> bool {
    *kind == WorkspaceType::Business || total.is_none_or(|t| used < t)
}

pub fn domain_gated(mode: InviteMode, room: bool, usable_domains: usize) -> bool {
    mode == InviteMode::Domain && room && usable_domains == 0
}

pub fn can_resend(invite: &Invite, domains: &[CustomDomain]) -> bool {
    if invite.kind != InviteKind::Provision {
        return true;
    }
    let Some(domain_id) = invite.custom_domain_id.as_deref() else {
        return true;
    };
    domains
        .iter()
        .find(|d| d.id == domain_id)
        .is_none_or(crate::domains::usable)
}

fn looks_like_email(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let clean = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace) && !s.contains('@');
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    clean(local) && clean(host) && clean(tld)
}

pub fn plausible_delivery(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let plain = |s: &str| !s.is_empty() && !s.contains(|c: char| c == '@' || c.is_whitespace());
    let Some((host, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    plain(local)
        && plain(host)
        && tld.chars().count() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
}

pub fn invite_link(origin: &str, token: &str) -> String {
    format!("{}/invite/{token}", origin.trim_end_matches('/'))
}

fn code(err: &ApiError) -> Option<&ErrorCode> {
    err.code()
}

pub fn workspace_error(err: &ApiError, fallback: impl FnOnce() -> String) -> String {
    match code(err) {
        Some(ErrorCode::RateLimited) => m::settings_member_err_rate_limited().to_owned(),
        Some(ErrorCode::Forbidden) => m::settings_member_err_forbidden().to_owned(),
        Some(ErrorCode::NotFound) => m::settings_member_err_not_found().to_owned(),
        Some(ErrorCode::Conflict) => m::settings_member_err_conflict().to_owned(),
        _ => fallback(),
    }
}

pub fn action_error(err: &ApiError, action: Action, name: &str) -> String {
    match (action, code(err)) {
        (Action::Resend, Some(ErrorCode::RateLimited)) => {
            m::settings_member_err_resend_too_soon().to_owned()
        }
        (Action::Resend, Some(ErrorCode::UnsupportedParameters)) => {
            m::settings_member_err_resend_no_email().to_owned()
        }
        (Action::Resend, _) => workspace_error(err, || m::settings_member_err_resend().to_owned()),
        (Action::Revoke, Some(ErrorCode::Conflict)) => {
            m::settings_member_err_invite_settled().to_owned()
        }
        (Action::Revoke, _) => workspace_error(err, || m::settings_member_err_revoke().to_owned()),
        (Action::Remove, _) => workspace_error(err, || m::settings_member_err_remove(name)),
        (Action::Promote, _) => workspace_error(err, || m::settings_member_err_promote(name)),
        (Action::Demote, _) => workspace_error(err, || m::settings_member_err_demote(name)),
    }
}

pub fn invite_error(err: &ApiError) -> String {
    match code(err) {
        Some(ErrorCode::Conflict) => m::settings_member_err_invite_conflict().to_owned(),
        _ => workspace_error(err, || m::settings_ceremony_member_error().to_owned()),
    }
}

pub fn accept_invite_error(err: &ApiError, inviter: &str) -> String {
    let inviter = inviter.trim();
    let who = if inviter.is_empty() {
        m::settings_family_accept_whoever()
    } else {
        inviter
    };
    match code(err) {
        Some(ErrorCode::FamilyFull) => m::settings_family_accept_err_full(who),
        Some(ErrorCode::InviteNotAcceptable) => {
            m::settings_family_accept_err_not_acceptable().to_owned()
        }
        Some(ErrorCode::InviteePlanConflict) => {
            m::settings_family_accept_err_plan_conflict().to_owned()
        }
        Some(ErrorCode::InviteeStoreBilled) => {
            m::settings_family_accept_err_store_billed().to_owned()
        }
        Some(ErrorCode::InviteeHasCustomDomain) => {
            m::settings_family_accept_err_custom_domain().to_owned()
        }
        Some(ErrorCode::InviteeAlreadyInFamily) => {
            m::settings_family_accept_err_already_in_family().to_owned()
        }
        Some(ErrorCode::NotFound) => m::settings_family_accept_err_not_found(who),
        Some(ErrorCode::RateLimited) => m::settings_family_accept_err_rate_limited().to_owned(),
        _ => m::settings_family_accept_err_default().to_owned(),
    }
}

pub fn family_invite_error(
    err: &ApiError,
    email: &str,
    seats: Option<u32>,
    hosted: &str,
) -> String {
    match code(err) {
        Some(ErrorCode::InviteeNotFound) => m::settings_family_invite_err_not_found(email),
        Some(ErrorCode::InviteePlanConflict) => m::settings_family_invite_err_plan_conflict(email),
        Some(ErrorCode::InviteeStoreBilled) => m::settings_family_invite_err_store_billed(email),
        Some(ErrorCode::InviteeAlreadyInFamily) => {
            m::settings_family_invite_err_already_in_family(email)
        }
        Some(ErrorCode::InviteeHasCustomDomain) => {
            m::settings_family_invite_err_custom_domain(email)
        }
        Some(ErrorCode::InviteeDomainNotShared) => {
            m::settings_family_invite_err_domain_not_shared(email, hosted)
        }
        Some(ErrorCode::FamilyFull) => match seats {
            Some(seats) => m::settings_family_invite_err_full(seats),
            None => m::settings_family_invite_err_full_generic().to_owned(),
        },
        Some(ErrorCode::RateLimited) => m::settings_family_invite_err_rate_limited().to_owned(),
        Some(ErrorCode::Conflict) => m::settings_family_invite_err_conflict(email),
        _ => m::settings_family_invite_err_default().to_owned(),
    }
}
