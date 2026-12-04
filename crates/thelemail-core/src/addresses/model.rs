use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{CollatorBorrowed, CollatorPreferences};
use thelemail_i18n::{ListType, format_list, m};

use super::delegates;
use crate::account::plans::{allows_custom_domains, allows_shared_domain_alias};
use crate::api::addresses::{AliasMember, SharedAlias};
use crate::api::billing::PlanCode;
use crate::api::delegations::SigningDelegation;
use crate::api::domains::CustomDomain;
use crate::api::read_delegations::ReadDelegation;
use crate::api::workspaces::Member;
use crate::compose::identities::AccountAddress;
use crate::domains::{BadgeKind, can_send, domain_badge, is_dormant, ownership_lapsing, usable};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressKind {
    Mailbox,
    Alias,
    Shared,
}

impl AddressKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mailbox => "mailbox",
            Self::Alias => "alias",
            Self::Shared => "shared",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressHealth {
    Live,
    Suspended,
    Paused,
    SendingOff,
    Lapsing,
}

impl AddressHealth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Suspended => "suspended",
            Self::Paused => "paused",
            Self::SendingOff => "sending_off",
            Self::Lapsing => "lapsing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryBlock {
    Already,
    Shared,
    NotMine,
    Suspended,
    Paused,
    SendingOff,
    Lapsing,
}

impl PrimaryBlock {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Already => "already",
            Self::Shared => "shared",
            Self::NotMine => "not_mine",
            Self::Suspended => "suspended",
            Self::Paused => "paused",
            Self::SendingOff => "sending_off",
            Self::Lapsing => "lapsing",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Brand,
    Neutral,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressPerson {
    pub account_id: String,
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressRow {
    pub id: String,
    pub shared_alias_id: Option<String>,
    pub email: String,
    pub local_part: String,
    pub domain: String,
    pub custom_domain_id: Option<String>,
    pub title: String,
    pub kind: AddressKind,
    pub owner_account_id: String,
    pub people: Vec<AddressPerson>,
    pub is_primary: bool,
    pub is_mine: bool,
    pub is_own_personal: bool,
    pub rotation_required: bool,
    pub health: AddressHealth,
    pub used_by: String,
    pub signer_summary: String,
    pub forward_summary: String,
    pub pending_summary: String,
    pub can_promote: bool,
    pub can_rename: bool,
    pub can_remove: bool,
    pub can_manage_people: bool,
    pub can_delegate: bool,
    pub can_forward: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressGroup {
    pub domain: String,
    pub own_domain: bool,
    pub badge: Option<(String, BadgeTone)>,
    pub count: String,
    pub rows: Vec<AddressRow>,
}

#[derive(Debug, Clone, Default)]
pub struct AddressContext {
    pub account_id: Option<String>,
    pub manage: bool,
    pub members: Vec<Member>,
    pub domains: Vec<CustomDomain>,
    pub platform_domains: Vec<String>,
    pub shared_aliases: Vec<SharedAlias>,
    pub full_name: Option<String>,
    pub delegations: HashMap<String, Vec<SigningDelegation>>,
    pub forwardings: HashMap<String, Vec<ReadDelegation>>,
}

static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    CollatorBorrowed::try_new(CollatorPreferences::default(), CollatorOptions::default())
        .expect("root collation")
});

fn compare(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|v| !v.is_empty())
}

impl AddressContext {
    fn is_me(&self, account_id: &str) -> bool {
        self.account_id.as_deref() == Some(account_id)
    }

    fn member(&self, account_id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.account_id == account_id)
    }
}

pub fn domain_of(email: &str) -> String {
    email
        .rfind('@')
        .map(|at| email[at + 1..].to_lowercase())
        .unwrap_or_default()
}

pub fn is_valid_local_part(value: &str) -> bool {
    let value = value.trim();
    let bytes = value.as_bytes();
    let edge = |b: &u8| b.is_ascii_alphanumeric();
    let inner = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    match bytes {
        [] => false,
        [only] => edge(only),
        [first, middle @ .., last] => edge(first) && edge(last) && middle.iter().all(inner),
    }
}

pub fn person_for(ctx: &AddressContext, account_id: &str) -> AddressPerson {
    if let Some(member) = ctx.member(account_id) {
        let name = present(Some(&member.full_name)).unwrap_or(&member.email);
        return AddressPerson {
            account_id: account_id.to_owned(),
            name: name.to_owned(),
            email: member.email.clone(),
        };
    }
    let name = if !account_id.is_empty() && ctx.is_me(account_id) {
        ctx.full_name
            .clone()
            .unwrap_or_else(|| m::settings_address_you().into())
    } else {
        m::settings_address_another_member().into()
    };
    AddressPerson {
        account_id: account_id.to_owned(),
        name,
        email: String::new(),
    }
}

pub fn used_by_label(ctx: &AddressContext, kind: AddressKind, people: &[AddressPerson]) -> String {
    if kind == AddressKind::Shared {
        let mine = people.iter().any(|p| ctx.is_me(&p.account_id));
        let n = people.len() as u64;
        return match (mine, n) {
            (true, 1) => m::settings_address_used_only_you().into(),
            (true, _) => m::settings_address_used_you_and_others(n.saturating_sub(1)),
            (false, _) => m::settings_address_used_people(n),
        };
    }
    match people.first() {
        None => String::new(),
        Some(owner) if ctx.is_me(&owner.account_id) => m::settings_address_you().into(),
        Some(owner) => owner.name.clone(),
    }
}

fn shared_people(members: &[AliasMember]) -> Vec<AddressPerson> {
    members
        .iter()
        .map(|m| AddressPerson {
            account_id: m.account_id.clone(),
            name: present(Some(&m.full_name)).unwrap_or(&m.email).to_owned(),
            email: m.email.clone(),
        })
        .collect()
}

pub fn address_health(address: &AccountAddress, domains: &[CustomDomain]) -> AddressHealth {
    let Some(domain_id) = present(address.custom_domain_id.as_deref()) else {
        return AddressHealth::Live;
    };
    let domain = domains.iter().find(|d| d.id == domain_id);
    if domain.is_some_and(is_dormant) {
        return AddressHealth::Paused;
    }
    if address.suspended {
        return AddressHealth::Suspended;
    }
    let Some(domain) = domain else {
        return AddressHealth::Live;
    };
    if !can_send(domain) {
        AddressHealth::SendingOff
    } else if ownership_lapsing(domain) {
        AddressHealth::Lapsing
    } else {
        AddressHealth::Live
    }
}

pub fn setup_blocked_note(row: &AddressRow) -> Option<String> {
    let domain = &row.domain;
    match row.health {
        AddressHealth::Suspended => Some(m::settings_address_setup_suspended(domain)),
        AddressHealth::Paused => Some(m::settings_address_setup_paused(domain)),
        AddressHealth::SendingOff => Some(m::settings_address_setup_sending(domain)),
        AddressHealth::Lapsing => Some(m::settings_address_setup_lapsing(domain)),
        AddressHealth::Live => None,
    }
}

pub fn primary_block(row: &AddressRow) -> Option<PrimaryBlock> {
    if row.kind == AddressKind::Shared {
        return Some(PrimaryBlock::Shared);
    }
    if !row.is_mine {
        return Some(PrimaryBlock::NotMine);
    }
    if row.is_primary {
        return Some(PrimaryBlock::Already);
    }
    match row.health {
        AddressHealth::Live => None,
        AddressHealth::Suspended => Some(PrimaryBlock::Suspended),
        AddressHealth::Paused => Some(PrimaryBlock::Paused),
        AddressHealth::SendingOff => Some(PrimaryBlock::SendingOff),
        AddressHealth::Lapsing => Some(PrimaryBlock::Lapsing),
    }
}

pub fn primary_block_note(block: Option<PrimaryBlock>, domain: &str) -> Option<String> {
    match block? {
        PrimaryBlock::Shared => Some(m::settings_address_primary_blocked_shared().into()),
        PrimaryBlock::Suspended => Some(m::settings_address_primary_blocked_suspended(domain)),
        PrimaryBlock::Paused => Some(m::settings_address_primary_blocked_paused(domain)),
        PrimaryBlock::SendingOff => Some(m::settings_address_primary_blocked_sending(domain)),
        PrimaryBlock::Lapsing => Some(m::settings_address_primary_blocked_lapsing(domain)),
        PrimaryBlock::Already | PrimaryBlock::NotMine => None,
    }
}

fn alias_for<'a>(ctx: &'a AddressContext, address: &AccountAddress) -> Option<&'a SharedAlias> {
    match present(address.shared_alias_id.as_deref()) {
        Some(id) => ctx.shared_aliases.iter().find(|a| a.id == id),
        None => ctx
            .shared_aliases
            .iter()
            .find(|a| a.address_id == address.id),
    }
}

fn title_of(
    ctx: &AddressContext,
    address: &AccountAddress,
    alias: Option<&SharedAlias>,
    is_mine: bool,
) -> String {
    if let Some(name) = present(alias.map(|a| a.name.as_str())) {
        return name.to_owned();
    }
    if let Some(name) = present(address.name.as_deref()) {
        return name.to_owned();
    }
    if is_mine && let Some(name) = present(ctx.full_name.as_deref()) {
        return name.to_owned();
    }
    if !is_mine
        && let Some(name) = present(
            ctx.member(&address.account_id)
                .map(|m| m.full_name.as_str()),
        )
    {
        return name.to_owned();
    }
    address.local_part.clone()
}

pub fn build_row(ctx: &AddressContext, address: &AccountAddress) -> AddressRow {
    let alias = alias_for(ctx, address);
    let own_domain = present(address.custom_domain_id.as_deref()).is_some();
    let kind = if alias.is_some() || address.shared {
        AddressKind::Shared
    } else if address.is_primary || !own_domain {
        AddressKind::Mailbox
    } else {
        AddressKind::Alias
    };
    let shared = kind == AddressKind::Shared;
    let is_mine = ctx.is_me(&address.account_id);
    let people = match (shared, alias) {
        (true, Some(alias)) => shared_people(&alias.members),
        (true, None) => Vec::new(),
        (false, _) => vec![person_for(ctx, &address.account_id)],
    };
    let own = !shared && is_mine;
    let mut row = AddressRow {
        id: address.id.clone(),
        shared_alias_id: alias
            .map(|a| a.id.clone())
            .or_else(|| present(address.shared_alias_id.as_deref()).map(str::to_owned)),
        email: address.email.clone(),
        local_part: address.local_part.clone(),
        domain: domain_of(&address.email),
        custom_domain_id: present(address.custom_domain_id.as_deref()).map(str::to_owned),
        title: title_of(ctx, address, alias, is_mine),
        kind,
        owner_account_id: address.account_id.clone(),
        people,
        is_primary: address.is_primary && is_mine,
        is_mine,
        is_own_personal: own,
        rotation_required: alias.is_some_and(|a| a.rotation_required),
        health: address_health(address, &ctx.domains),
        used_by: String::new(),
        signer_summary: ctx
            .delegations
            .get(&address.id)
            .map(|d| delegates::signer_summary(d))
            .unwrap_or_default(),
        forward_summary: ctx
            .forwardings
            .get(&address.id)
            .map(|f| delegates::forward_summary(f))
            .unwrap_or_default(),
        pending_summary: ctx
            .forwardings
            .get(&address.id)
            .map(|f| delegates::pending_summary(f))
            .unwrap_or_default(),
        can_promote: false,
        can_rename: own || (shared && ctx.manage),
        can_remove: (own_domain || shared)
            && !address.is_primary
            && (own || (kind != AddressKind::Mailbox && ctx.manage)),
        can_manage_people: shared && ctx.manage,
        can_delegate: own_domain && own,
        can_forward: own_domain && (own || (shared && ctx.manage)),
    };
    row.can_promote = primary_block(&row).is_none();
    if !(shared && alias.is_none()) {
        row.used_by = used_by_label(ctx, row.kind, &row.people);
    }
    row
}

const PLATFORM_GROUP: &str = "@platform";

fn group_tone(kind: BadgeKind) -> BadgeTone {
    match kind {
        BadgeKind::Success => BadgeTone::Brand,
        BadgeKind::Warning => BadgeTone::Warning,
        BadgeKind::Info | BadgeKind::Neutral => BadgeTone::Neutral,
    }
}

fn group_badge(
    own_domain: bool,
    domain: Option<&CustomDomain>,
    listed: usize,
) -> Option<(String, BadgeTone)> {
    if !own_domain {
        return Some((
            m::settings_address_group_included().into(),
            BadgeTone::Neutral,
        ));
    }
    let mut domain = domain?.clone();
    domain.address_count = domain.address_count.max(listed as i64);
    let badge = domain_badge(&domain);
    Some((badge.label, group_tone(badge.kind)))
}

pub fn group_by_domain(ctx: &AddressContext, rows: Vec<AddressRow>) -> Vec<AddressGroup> {
    let key_of = |row: &AddressRow| {
        if ctx.platform_domains.contains(&row.domain) {
            PLATFORM_GROUP.to_owned()
        } else {
            row.domain.clone()
        }
    };
    let mut order: Vec<String> = Vec::new();
    let mut groups: Vec<Vec<AddressRow>> = Vec::new();
    for row in rows {
        let key = key_of(&row);
        match order.iter().position(|k| *k == key) {
            Some(i) => groups[i].push(row),
            None => {
                order.push(key);
                groups.push(vec![row]);
            }
        }
    }
    let owned: Vec<String> = ctx
        .domains
        .iter()
        .map(|d| d.domain.to_lowercase())
        .collect();
    let mut keyed: Vec<(String, Vec<AddressRow>)> = order.into_iter().zip(groups).collect();
    keyed.sort_by(|(a, _), (b, _)| {
        let rank = |k: &String| usize::from(!owned.contains(k));
        rank(a).cmp(&rank(b)).then_with(|| compare(a, b))
    });
    let platform_rank = |domain: &str| {
        ctx.platform_domains
            .iter()
            .position(|d| d == domain)
            .map_or(-1, |i| i as i64)
    };
    keyed
        .into_iter()
        .map(|(key, mut list)| {
            let primary_handle = list
                .iter()
                .find(|r| r.is_primary)
                .map(|r| r.local_part.clone());
            let rank = |r: &AddressRow| {
                if r.is_primary {
                    0
                } else if Some(&r.local_part) == primary_handle.as_ref() {
                    1
                } else {
                    2
                }
            };
            list.sort_by(|a, b| {
                if rank(a) != rank(b) {
                    return rank(a).cmp(&rank(b));
                }
                if a.local_part != b.local_part {
                    return compare(&a.local_part, &b.local_part);
                }
                platform_rank(&a.domain)
                    .cmp(&platform_rank(&b.domain))
                    .then_with(|| compare(&a.email, &b.email))
            });
            let own_domain = key != PLATFORM_GROUP;
            let domain_row = ctx.domains.iter().find(|d| d.domain.to_lowercase() == key);
            let domain = if own_domain {
                key.clone()
            } else {
                let present: Vec<&String> = ctx
                    .platform_domains
                    .iter()
                    .filter(|d| list.iter().any(|r| r.domain == **d))
                    .collect();
                format_list(ListType::Conjunction, &present)
            };
            AddressGroup {
                domain,
                own_domain,
                badge: group_badge(own_domain, domain_row, list.len()),
                count: m::settings_address_group_count(list.len() as u64),
                rows: list,
            }
        })
        .collect()
}

pub fn dedupe_addresses(lists: &[&[AccountAddress]]) -> Vec<AccountAddress> {
    let mut seen = HashSet::new();
    lists
        .iter()
        .flat_map(|list| list.iter())
        .filter(|a| seen.insert(a.id.clone()))
        .cloned()
        .collect()
}

pub fn visible_shared_aliases(
    manage: bool,
    workspace: &[SharedAlias],
    mine: &[SharedAlias],
) -> Vec<SharedAlias> {
    let workspace: &[SharedAlias] = if manage { workspace } else { &[] };
    let known: HashSet<&str> = workspace.iter().map(|a| a.id.as_str()).collect();
    workspace
        .iter()
        .chain(mine.iter().filter(|a| !known.contains(a.id.as_str())))
        .cloned()
        .collect()
}

pub fn lede_for(ctx: &AddressContext, row: &AddressRow) -> String {
    let domain = &row.domain;
    if row.kind == AddressKind::Shared {
        return m::settings_address_lede_shared(domain);
    }
    if row.is_mine {
        return if row.kind == AddressKind::Alias {
            m::settings_address_lede_own_alias(domain)
        } else {
            m::settings_address_lede_mailbox(domain)
        };
    }
    let owner = person_for(ctx, &row.owner_account_id);
    m::settings_address_lede_other_alias(domain, owner.name)
}

pub fn plan_note(code: Option<&PlanCode>, shared_slot_used: bool, domain: &str) -> Option<String> {
    let domains = allows_custom_domains(code);
    let shared = allows_shared_domain_alias(code);
    match (domains, shared, shared_slot_used) {
        (true, true, true) => Some(m::settings_address_plan_note_used(domain)),
        (true, true, false) => Some(m::settings_address_plan_note_free(domain)),
        (true, false, _) => Some(m::settings_address_plan_note_domains().into()),
        (false, true, true) => Some(m::settings_address_plan_note_shared_used(domain)),
        (false, true, false) => Some(m::settings_address_plan_note_shared_free(domain)),
        (false, false, _) => None,
    }
}

pub fn usable_domains(domains: &[CustomDomain]) -> Vec<&CustomDomain> {
    domains.iter().filter(|d| usable(d)).collect()
}

pub fn initials_of(full_name: &str, email: &str) -> String {
    let source = if full_name.is_empty() {
        email
    } else {
        full_name
    }
    .trim();
    let parts: Vec<&str> = source
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.')
        .filter(|p| !p.is_empty())
        .collect();
    let first = |i: usize| parts.get(i).and_then(|p| p.chars().next());
    let initials: String = first(0)
        .into_iter()
        .chain(first(1))
        .collect::<String>()
        .to_uppercase();
    if initials.is_empty() {
        source.chars().take(2).collect::<String>().to_uppercase()
    } else {
        initials
    }
}

#[cfg(test)]
mod tests;
