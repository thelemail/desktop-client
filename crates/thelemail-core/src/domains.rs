use thelemail_i18n::m;

use crate::api::domains::{CheckResult, CheckStage, CheckState, CustomDomain, DomainStatus};

pub mod errors;
pub mod input;
pub mod poll;
pub mod store;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DomainStep {
    Ownership,
    Sending,
    Recipients,
    Routing,
    Done,
}

pub const DOMAIN_STEPS: [DomainStep; 5] = [
    DomainStep::Ownership,
    DomainStep::Sending,
    DomainStep::Recipients,
    DomainStep::Routing,
    DomainStep::Done,
];

pub const LADDER: [DomainStep; 4] = [
    DomainStep::Ownership,
    DomainStep::Sending,
    DomainStep::Recipients,
    DomainStep::Routing,
];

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

    pub fn parse(value: &str) -> Option<Self> {
        DOMAIN_STEPS.into_iter().find(|s| s.as_str() == value)
    }

    fn index(self) -> usize {
        DOMAIN_STEPS.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn number(self) -> usize {
        self.index() + 1
    }

    pub fn next(self) -> Self {
        DOMAIN_STEPS[(self.index() + 1).min(DOMAIN_STEPS.len() - 1)]
    }

    pub fn previous(self) -> Self {
        DOMAIN_STEPS[self.index().saturating_sub(1)]
    }

    pub fn phase(self) -> Option<CheckStage> {
        match self {
            Self::Ownership => Some(CheckStage::Ownership),
            Self::Sending => Some(CheckStage::Sending),
            Self::Routing => Some(CheckStage::Routing),
            Self::Recipients | Self::Done => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ownership => m::settings_domains_step_ownership(),
            Self::Sending => m::settings_domains_step_sending(),
            Self::Recipients => m::settings_domains_step_recipients(),
            Self::Routing => m::settings_domains_step_routing(),
            Self::Done => m::settings_domains_step_done(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageCheckState {
    Idle,
    Running,
    Expired,
    Verified,
}

impl StageCheckState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::Expired => "expired",
            Self::Verified => "verified",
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

impl DomainState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lapsing => "lapsing",
            Self::Paused => "paused",
            Self::Verifying => "verifying",
            Self::Expired => "expired",
            Self::Live => "live",
            Self::Failed => "failed",
            Self::NotReceiving => "not_receiving",
            Self::Ready => "ready",
            Self::Owned => "owned",
            Self::NotStarted => "not_started",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Success,
    Warning,
    Info,
    Neutral,
}

impl BadgeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Neutral => "neutral",
        }
    }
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

pub fn ownership_proven(d: &CustomDomain) -> bool {
    ownership_verified(d) && !is_dormant(d)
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

pub fn step_complete(d: &CustomDomain, step: DomainStep) -> bool {
    match step {
        DomainStep::Ownership => ownership_verified(d) && !set(&d.ownership_missing_since),
        DomainStep::Sending => sending_verified(d),
        DomainStep::Recipients => {
            sending_verified(d) && (d.address_count > 0 || routing_verified(d))
        }
        DomainStep::Routing => routing_verified(d),
        DomainStep::Done => routing_verified(d) && !ownership_lapsing(d),
    }
}

pub fn step_reachable(d: &CustomDomain, step: DomainStep) -> bool {
    match step {
        DomainStep::Ownership => true,
        DomainStep::Sending => ownership_verified(d),
        DomainStep::Recipients => sending_verified(d),
        DomainStep::Routing => step_complete(d, DomainStep::Recipients),
        DomainStep::Done => step_complete(d, DomainStep::Done),
    }
}

pub fn resume_step(d: &CustomDomain) -> DomainStep {
    if !step_complete(d, DomainStep::Ownership) {
        return DomainStep::Ownership;
    }
    if !sending_verified(d) {
        return DomainStep::Sending;
    }
    if !step_complete(d, DomainStep::Recipients) {
        return DomainStep::Recipients;
    }
    if !set(&d.mx_verified_at) {
        return DomainStep::Routing;
    }
    DomainStep::Done
}

pub fn reachable_step(d: &CustomDomain, step: DomainStep) -> DomainStep {
    if step_reachable(d, step) {
        step
    } else {
        resume_step(d)
    }
}

pub fn steps_left(d: &CustomDomain) -> usize {
    LADDER.iter().filter(|s| !step_complete(d, **s)).count()
}

fn stage_verified(d: &CustomDomain, stage: &CheckStage) -> bool {
    match stage {
        CheckStage::Ownership => step_complete(d, DomainStep::Ownership),
        CheckStage::Sending => sending_verified(d),
        CheckStage::Routing => routing_verified(d),
        CheckStage::Other(_) => false,
    }
}

pub fn stage_check_state(d: &CustomDomain, stage: &CheckStage) -> StageCheckState {
    if stage_verified(d, stage) {
        return StageCheckState::Verified;
    }
    match &d.check {
        Some(c) if &c.stage == stage => match c.state {
            CheckState::Running => StageCheckState::Running,
            CheckState::Expired => StageCheckState::Expired,
            CheckState::Other(_) => StageCheckState::Idle,
        },
        _ => StageCheckState::Idle,
    }
}

pub fn check_running(d: &CustomDomain) -> bool {
    d.check
        .as_ref()
        .is_some_and(|c| c.state == CheckState::Running)
}

pub fn can_request_check(d: &CustomDomain, stage: &CheckStage, manage: bool) -> bool {
    if !manage || check_running(d) || d.actionable_stage.as_ref() != Some(stage) {
        return false;
    }
    matches!(
        stage_check_state(d, stage),
        StageCheckState::Idle | StageCheckState::Expired
    )
}

pub fn step_running(d: &CustomDomain, step: DomainStep) -> bool {
    step.phase()
        .is_some_and(|stage| stage_check_state(d, &stage) == StageCheckState::Running)
}

pub fn reason_stage(code: &CheckResult) -> Option<CheckStage> {
    match code {
        CheckResult::OwnershipMissing
        | CheckResult::OwnershipMismatch
        | CheckResult::OwnershipWildcard
        | CheckResult::ClaimedElsewhere => Some(CheckStage::Ownership),
        CheckResult::DkimMissing
        | CheckResult::DkimMismatch
        | CheckResult::SpfMissing
        | CheckResult::SpfMismatch
        | CheckResult::DmarcMissing => Some(CheckStage::Sending),
        CheckResult::MxMissing | CheckResult::MxMismatch => Some(CheckStage::Routing),
        CheckResult::DnsUnavailable | CheckResult::Other(_) => None,
    }
}

fn present(code: Option<&CheckResult>) -> Option<&CheckResult> {
    code.filter(|c| !matches!(c, CheckResult::Other(v) if v.is_empty()))
}

pub fn reason_stands(d: &CustomDomain, code: Option<&CheckResult>) -> bool {
    let Some(code) = present(code) else {
        return false;
    };
    match reason_stage(code) {
        Some(stage) => stage_check_state(d, &stage) != StageCheckState::Verified,
        None => !step_complete(d, DomainStep::Done),
    }
}

pub fn reason_message(code: Option<&CheckResult>) -> Option<&'static str> {
    Some(match present(code)? {
        CheckResult::OwnershipMissing => m::settings_domains_reason_ownership_missing(),
        CheckResult::OwnershipMismatch => m::settings_domains_reason_ownership_mismatch(),
        CheckResult::OwnershipWildcard => m::settings_domains_reason_ownership_wildcard(),
        CheckResult::ClaimedElsewhere => m::settings_domains_reason_claimed_elsewhere(),
        CheckResult::DkimMissing => m::settings_domains_reason_dkim_missing(),
        CheckResult::DkimMismatch => m::settings_domains_reason_dkim_mismatch(),
        CheckResult::SpfMissing => m::settings_domains_reason_spf_missing(),
        CheckResult::SpfMismatch => m::settings_domains_reason_spf_mismatch(),
        CheckResult::DmarcMissing => m::settings_domains_reason_dmarc_missing(),
        CheckResult::MxMissing => m::settings_domains_reason_mx_missing(),
        CheckResult::MxMismatch => m::settings_domains_reason_mx_mismatch(),
        CheckResult::DnsUnavailable => m::settings_domains_reason_dns_unavailable(),
        CheckResult::Other(_) => m::settings_domains_reason_unknown(),
    })
}

pub fn current_reason(d: &CustomDomain) -> Option<&CheckResult> {
    d.check
        .as_ref()
        .and_then(|c| c.result.as_ref())
        .or(d.last_error.as_ref())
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
