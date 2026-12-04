use thelemail_i18n::m;

use crate::api::domains::{CheckStage, CheckState, CustomDomain, DomainStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainStep {
    Ownership,
    Sending,
    Recipients,
    Routing,
    Done,
}

impl DomainStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ownership => "ownership",
            Self::Sending => "sending",
            Self::Recipients => "recipients",
            Self::Routing => "routing",
            Self::Done => "done",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainState {
    Lapsing,
    Paused,
    Verifying,
    Expired,
    Live,
    Failed,
    NotReceiving,
    Ready,
    Owned,
    NotStarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Success,
    Warning,
    Info,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainBadge {
    pub state: DomainState,
    pub label: String,
    pub kind: BadgeKind,
}

fn set(value: &Option<String>) -> bool {
    value.as_deref().is_some_and(|v| !v.is_empty())
}

fn claimed(d: &CustomDomain) -> bool {
    d.status != DomainStatus::Pending
}

pub fn ownership_verified(d: &CustomDomain) -> bool {
    claimed(d) && set(&d.ownership_verified_at)
}

pub fn sending_verified(d: &CustomDomain) -> bool {
    ownership_verified(d)
        && set(&d.dkim_verified_at)
        && set(&d.spf_verified_at)
        && set(&d.dmarc_verified_at)
}

pub fn routing_verified(d: &CustomDomain) -> bool {
    sending_verified(d) && set(&d.mx_verified_at)
}

pub fn ownership_lapsing(d: &CustomDomain) -> bool {
    ownership_verified(d) && set(&d.ownership_missing_since)
}

pub fn is_dormant(d: &CustomDomain) -> bool {
    set(&d.dormant_at)
}

pub fn can_send(d: &CustomDomain) -> bool {
    sending_verified(d) && !is_dormant(d)
}

pub fn inbound_live(d: &CustomDomain) -> bool {
    routing_verified(d) && !is_dormant(d)
}

pub fn usable(d: &CustomDomain) -> bool {
    can_send(d) && !ownership_lapsing(d)
}

fn recipients_complete(d: &CustomDomain) -> bool {
    sending_verified(d) && (d.address_count > 0 || routing_verified(d))
}

pub fn resume_step(d: &CustomDomain) -> DomainStep {
    if !(ownership_verified(d) && !set(&d.ownership_missing_since)) {
        return DomainStep::Ownership;
    }
    if !sending_verified(d) {
        return DomainStep::Sending;
    }
    if !recipients_complete(d) {
        return DomainStep::Recipients;
    }
    if !set(&d.mx_verified_at) {
        return DomainStep::Routing;
    }
    DomainStep::Done
}

pub fn domain_state(d: &CustomDomain) -> DomainState {
    let check = d.check.as_ref().map(|c| &c.state);
    if ownership_lapsing(d) {
        DomainState::Lapsing
    } else if is_dormant(d) {
        DomainState::Paused
    } else if check == Some(&CheckState::Running) {
        DomainState::Verifying
    } else if check == Some(&CheckState::Expired) {
        DomainState::Expired
    } else if routing_verified(d) {
        DomainState::Live
    } else if d.status == DomainStatus::Failed {
        DomainState::Failed
    } else if d.address_count > 0 {
        DomainState::NotReceiving
    } else if sending_verified(d) {
        DomainState::Ready
    } else if ownership_verified(d) {
        DomainState::Owned
    } else {
        DomainState::NotStarted
    }
}

fn state_label(d: &CustomDomain, state: DomainState) -> String {
    match state {
        DomainState::Lapsing => m::settings_domains_status_lapsing().into(),
        DomainState::Paused => m::settings_domains_status_paused().into(),
        DomainState::Verifying => match d.check.as_ref().map(|c| &c.stage) {
            Some(CheckStage::Sending) => m::settings_domains_status_verifying_sending().into(),
            Some(CheckStage::Routing) => m::settings_domains_status_verifying_routing().into(),
            _ => m::settings_domains_status_verifying_ownership().into(),
        },
        DomainState::Expired => m::settings_domains_status_expired().into(),
        DomainState::Live => m::settings_domains_status_active().into(),
        DomainState::Failed => m::settings_domains_status_failed().into(),
        DomainState::NotReceiving => m::settings_domains_status_not_receiving().into(),
        DomainState::Ready => m::settings_domains_status_ready().into(),
        DomainState::Owned => m::settings_domains_status_owned().into(),
        DomainState::NotStarted => m::settings_domains_status_pending().into(),
    }
}

fn state_kind(state: DomainState) -> BadgeKind {
    match state {
        DomainState::Live => BadgeKind::Success,
        DomainState::Verifying | DomainState::Ready | DomainState::Owned => BadgeKind::Info,
        DomainState::NotStarted => BadgeKind::Neutral,
        _ => BadgeKind::Warning,
    }
}

pub fn domain_badge(d: &CustomDomain) -> DomainBadge {
    let state = domain_state(d);
    DomainBadge {
        state,
        label: state_label(d, state),
        kind: state_kind(state),
    }
}
