use serde::Deserialize;
use serde_json::Value;
use thelemail_i18n::dates::{DateStyle, format_date_spelled};
use thelemail_i18n::m;

use super::dates::parse_ms;
use crate::api::billing::{BillingProvider, PlanCode, Subscription};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    Blocker,
    Stops,
    Warn,
    Unaffected,
}

const ORDER: [Severity; 4] = [
    Severity::Blocker,
    Severity::Stops,
    Severity::Warn,
    Severity::Unaffected,
];

impl Severity {
    pub fn parse(raw: Option<&Value>) -> Self {
        match raw.and_then(Value::as_str) {
            Some("blocker") => Self::Blocker,
            Some("stops") => Self::Stops,
            Some("unaffected") => Self::Unaffected,
            _ => Self::Warn,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blocker => "blocker",
            Self::Stops => "stops",
            Self::Warn => "warn",
            Self::Unaffected => "unaffected",
        }
    }

    fn rank(self) -> usize {
        ORDER.iter().position(|s| *s == self).unwrap_or(ORDER.len())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IneligibleReason {
    NotOwner,
    AlreadyFree,
    NoFreeTier,
    NoSubscription,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Domain {
    pub domain: String,
    #[serde(default)]
    pub address_count: u64,
    #[serde(default)]
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mailbox {
    pub email: String,
    #[serde(default)]
    pub full_name: Option<String>,
    #[serde(default)]
    pub bytes_used: u64,
    #[serde(default)]
    pub bytes_over: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub capability: String,
    pub severity: Severity,
    pub title: String,
    pub summary: String,
    pub domains: Option<Vec<Domain>>,
    pub mailboxes: Option<Vec<Mailbox>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub eligible: bool,
    pub ineligible_reason: Option<IneligibleReason>,
    pub blocked: bool,
    pub current_plan_code: Option<PlanCode>,
    pub target_plan_code: Option<PlanCode>,
    pub provider: Option<BillingProvider>,
    pub store_cancellation_required: Option<bool>,
    pub effective_at: Option<String>,
    pub storage_bytes_per_mailbox: Option<u64>,
    pub seat_limit: Option<u64>,
    pub over_quota_grace_days: Option<u64>,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub severity: Severity,
    pub heading: String,
    pub findings: Vec<Finding>,
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_owned)
}

fn list<T: for<'de> Deserialize<'de>>(v: Option<&Value>) -> Option<Vec<T>> {
    let items = v?.as_array()?;
    Some(
        items
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect(),
    )
}

fn finding(raw: &Value) -> Finding {
    Finding {
        capability: text(raw.get("capability")).unwrap_or_else(|| "unknown".to_owned()),
        severity: Severity::parse(raw.get("severity")),
        title: text(raw.get("title")).unwrap_or_default(),
        summary: text(raw.get("summary")).unwrap_or_default(),
        domains: list(raw.get("domains")),
        mailboxes: list(raw.get("mailboxes")),
    }
}

fn reason(v: Option<&Value>) -> Option<IneligibleReason> {
    Some(match v?.as_str()? {
        "not_owner" => IneligibleReason::NotOwner,
        "already_free" => IneligibleReason::AlreadyFree,
        "no_free_tier" => IneligibleReason::NoFreeTier,
        "no_subscription" => IneligibleReason::NoSubscription,
        _ => IneligibleReason::Other,
    })
}

pub fn parse_preview(raw: &Value) -> Preview {
    let findings: Vec<Finding> = raw
        .get("findings")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(finding).collect())
        .unwrap_or_default();
    let blocked = raw
        .get("blocked")
        .and_then(Value::as_bool)
        .unwrap_or_else(|| findings.iter().any(|f| f.severity == Severity::Blocker));
    Preview {
        eligible: raw.get("eligible").and_then(Value::as_bool) == Some(true),
        ineligible_reason: reason(raw.get("ineligibleReason")),
        blocked,
        current_plan_code: text(raw.get("currentPlanCode")).map(PlanCode::from),
        target_plan_code: text(raw.get("targetPlanCode")).map(PlanCode::from),
        provider: text(raw.get("provider")).map(BillingProvider::from),
        store_cancellation_required: raw
            .get("storeCancellationRequired")
            .and_then(Value::as_bool),
        effective_at: text(raw.get("effectiveAt")),
        storage_bytes_per_mailbox: raw.get("storageBytesPerMailbox").and_then(Value::as_u64),
        seat_limit: raw.get("seatLimit").and_then(Value::as_u64),
        over_quota_grace_days: raw.get("overQuotaGraceDays").and_then(Value::as_u64),
        findings,
    }
}

pub fn sort_impact(findings: &[Finding]) -> Vec<Finding> {
    let mut out = findings.to_vec();
    out.sort_by_key(|f| f.severity.rank());
    out
}

pub fn groups(preview: &Preview) -> Vec<Group> {
    ORDER
        .iter()
        .filter_map(|&severity| {
            let findings: Vec<Finding> = preview
                .findings
                .iter()
                .filter(|f| f.severity == severity)
                .cloned()
                .collect();
            (!findings.is_empty()).then(|| Group {
                severity,
                heading: group_heading(severity, findings.len()),
                findings,
            })
        })
        .collect()
}

fn group_heading(severity: Severity, count: usize) -> String {
    match severity {
        Severity::Blocker => m::lc_impact_group_blocker().to_owned(),
        Severity::Stops => m::lc_impact_group_stops().to_owned(),
        Severity::Warn => m::lc_impact_group_warn().to_owned(),
        Severity::Unaffected => m::lc_impact_group_unaffected_count(count),
    }
}

pub fn severity_label(severity: Severity) -> &'static str {
    match severity {
        Severity::Blocker => m::lc_impact_severity_blocker(),
        Severity::Stops => m::lc_impact_severity_stops(),
        Severity::Warn => m::lc_impact_severity_warn(),
        Severity::Unaffected => m::lc_impact_severity_unaffected(),
    }
}

pub fn can_confirm(preview: Option<&Preview>) -> bool {
    preview.is_some_and(|p| p.eligible && !p.blocked)
}

pub fn entry_point_visible(sub: Option<&Subscription>) -> bool {
    let Some(sub) = sub else {
        return false;
    };
    sub.downgrade_eligible == Some(true)
        && !matches!(sub.plan_code, Some(PlanCode::Free | PlanCode::FreeFamily))
}

fn free_name(code: &PlanCode) -> &'static str {
    match code {
        PlanCode::FreeFamily => m::lc_plan_free_family_name(),
        _ => m::lc_plan_free_name(),
    }
}

pub fn target_plan_name(preview: Option<&Preview>) -> &'static str {
    match preview.and_then(|p| p.target_plan_code.as_ref()) {
        None => m::lc_downgrade_target_default(),
        Some(code) => free_name(code),
    }
}

pub fn store_cancel_required(preview: Option<&Preview>) -> bool {
    let Some(preview) = preview else {
        return false;
    };
    preview.store_cancellation_required.unwrap_or(matches!(
        preview.provider,
        Some(BillingProvider::Apple | BillingProvider::GooglePlay)
    ))
}

pub fn format_day(iso: Option<&str>, style: &DateStyle) -> Option<String> {
    parse_ms(iso?).map(|ms| format_date_spelled(ms, style))
}

pub fn scheduled_line(sub: Option<&Subscription>, style: &DateStyle) -> Option<String> {
    let sub = sub?;
    let plan = free_name(sub.pending_plan_code.as_ref()?);
    Some(
        match format_day(sub.pending_plan_effective_at.as_deref(), style) {
            Some(date) => m::lc_downgrade_scheduled_on(plan, date),
            None => m::lc_downgrade_scheduled_period_end(plan),
        },
    )
}

pub fn ineligible_message(preview: Option<&Preview>, workspace: &str) -> Option<String> {
    let preview = preview.filter(|p| !p.eligible)?;
    Some(match preview.ineligible_reason {
        Some(IneligibleReason::NotOwner) => m::lc_downgrade_ineligible_not_owner(workspace),
        Some(IneligibleReason::AlreadyFree) => m::lc_downgrade_ineligible_already_free().to_owned(),
        Some(IneligibleReason::NoFreeTier) => m::lc_downgrade_ineligible_no_free_tier().to_owned(),
        Some(IneligibleReason::NoSubscription) => {
            m::lc_downgrade_ineligible_no_subscription().to_owned()
        }
        _ => m::lc_downgrade_ineligible_default().to_owned(),
    })
}
