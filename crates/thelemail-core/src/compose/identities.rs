use crate::collections::rules::js_trim;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityKind {
    Default,
    Identity,
    Alias,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountAddress {
    pub id: String,
    pub account_id: String,
    pub email: String,
    pub local_part: String,
    pub custom_domain_id: Option<String>,
    pub name: Option<String>,
    pub shared: bool,
    pub is_primary: bool,
    pub shared_alias_id: Option<String>,
    pub suspended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendIdentity {
    pub name: String,
    pub email: String,
    pub kind: IdentityKind,
    pub address_id: String,
    pub alias_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FromChoice {
    pub identity: Option<SendIdentity>,
    pub unavailable: Option<String>,
}

pub fn identity_label(name: Option<&str>, email: &str) -> String {
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!("{name} <{email}>"),
        None => email.to_owned(),
    }
}

pub fn reply_choices<'a>(
    addresses: &'a [AccountAddress],
    keep: Option<&str>,
) -> Vec<&'a AccountAddress> {
    addresses
        .iter()
        .filter(|a| !a.shared && (!a.suspended || Some(a.id.as_str()) == keep))
        .collect()
}

pub fn send_identity_of(a: &AccountAddress, full_name: Option<&str>) -> SendIdentity {
    let label = if a.shared {
        a.name.clone().unwrap_or_else(|| a.email.clone())
    } else {
        a.name
            .clone()
            .or_else(|| full_name.map(str::to_owned))
            .unwrap_or_else(|| a.email.clone())
    };
    SendIdentity {
        name: label,
        email: a.email.clone(),
        kind: if a.shared {
            IdentityKind::Alias
        } else if a.is_primary {
            IdentityKind::Default
        } else {
            IdentityKind::Identity
        },
        address_id: a.id.clone(),
        alias_id: a.shared_alias_id.clone(),
    }
}

pub fn choose_from(options: &[SendIdentity], wanted: Option<&str>) -> FromChoice {
    let want = js_trim(wanted.unwrap_or(""));
    let key = want.to_lowercase();
    let hit = (!key.is_empty())
        .then(|| options.iter().find(|o| o.email.to_lowercase() == key))
        .flatten();
    let fallback = options
        .iter()
        .find(|o| o.kind == IdentityKind::Default)
        .or_else(|| options.iter().find(|o| o.kind != IdentityKind::Alias))
        .or_else(|| options.first());
    FromChoice {
        identity: hit.or(fallback).cloned(),
        unavailable: (!key.is_empty() && hit.is_none()).then(|| want.to_owned()),
    }
}

pub fn from_needs_choice(
    choice: &FromChoice,
    pinned: Option<&str>,
    suspended: impl Fn(&str) -> bool,
) -> bool {
    let Some(gone) = choice.unavailable.as_deref().filter(|g| !g.is_empty()) else {
        return false;
    };
    if suspended(gone) {
        return true;
    }
    pinned
        .filter(|p| !p.is_empty())
        .is_some_and(|p| js_trim(p).to_lowercase() == js_trim(gone).to_lowercase())
}

pub fn identity_options(
    addresses: &[AccountAddress],
    full_name: Option<&str>,
    email: &str,
) -> Vec<SendIdentity> {
    if addresses.is_empty() {
        return vec![SendIdentity {
            name: full_name.unwrap_or(email).to_owned(),
            email: email.to_owned(),
            kind: IdentityKind::Default,
            address_id: String::new(),
            alias_id: None,
        }];
    }
    addresses
        .iter()
        .filter(|a| !a.suspended)
        .map(|a| send_identity_of(a, full_name))
        .collect()
}

pub fn address_by_email<'a>(
    addresses: &'a [AccountAddress],
    email: &str,
) -> Option<&'a AccountAddress> {
    let key = js_trim(email).to_lowercase();
    addresses.iter().find(|a| a.email.to_lowercase() == key)
}
