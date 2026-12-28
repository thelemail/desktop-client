use crate::account::plans::is_free_plan;
use crate::api::billing::{Subscription, SubscriptionStatus};
use crate::api::domains::{CustomDomain, DomainStatus};
use crate::domains::{DomainStep, is_dormant, ownership_lapsing, resume_step};
use crate::lifecycle::parse_ms;
use crate::policy::Standing;
use thelemail_trust::policy::Level;

pub const STORAGE_WARN_RATIO: f64 = 0.9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemAlert {
    UpdateRequired,
    PolicyReset,
    SendsPaused,
    PaymentOverdue,
    DomainLapse {
        id: String,
        domain: String,
        release_at: i64,
    },
    DnsFailing {
        id: String,
        domain: String,
        step: DomainStep,
        more: u64,
    },
    StorageAlmostFull {
        used: u64,
        limit: u64,
        free: bool,
    },
}

impl SystemAlert {
    pub fn key(&self) -> String {
        match self {
            Self::UpdateRequired => "update".to_owned(),
            Self::PolicyReset => "policy-reset".to_owned(),
            Self::SendsPaused => "policy-paused".to_owned(),
            Self::PaymentOverdue => "payment".to_owned(),
            Self::DomainLapse { id, .. } => format!("lapse-{id}"),
            Self::DnsFailing { .. } => "dns".to_owned(),
            Self::StorageAlmostFull { .. } => "storage".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub update_required: bool,
    pub policy: Option<Standing>,
    pub subscription: Option<&'a Subscription>,
    pub domains: &'a [CustomDomain],
}

pub fn system_alerts(input: Inputs<'_>) -> Vec<SystemAlert> {
    let mut out = Vec::new();
    if input.update_required {
        out.push(SystemAlert::UpdateRequired);
    }
    match input.policy {
        Some(Standing::NeedsReset) => out.push(SystemAlert::PolicyReset),
        Some(Standing::Closed | Standing::At(Level::SendsPaused)) => {
            out.push(SystemAlert::SendsPaused)
        }
        _ => {}
    }
    let sub = input.subscription;
    if sub.is_some_and(|s| s.status == SubscriptionStatus::PastDue) {
        out.push(SystemAlert::PaymentOverdue);
    }
    out.extend(input.domains.iter().filter_map(|d| {
        if !ownership_lapsing(d) {
            return None;
        }
        let release_at = d.release_at.as_deref().and_then(parse_ms)?;
        Some(SystemAlert::DomainLapse {
            id: d.id.clone(),
            domain: d.domain.clone(),
            release_at,
        })
    }));
    let failed: Vec<&CustomDomain> = input
        .domains
        .iter()
        .filter(|d| d.status == DomainStatus::Failed && !is_dormant(d) && !ownership_lapsing(d))
        .collect();
    if let Some(first) = failed.first() {
        out.push(SystemAlert::DnsFailing {
            id: first.id.clone(),
            domain: first.domain.clone(),
            step: resume_step(first),
            more: failed.len() as u64 - 1,
        });
    }
    if let Some(s) = sub {
        let used = s.storage_bytes_used.unwrap_or(0);
        let limit = s.storage_bytes_limit.unwrap_or(0);
        if limit > 0 && used as f64 / limit as f64 >= STORAGE_WARN_RATIO {
            out.push(SystemAlert::StorageAlmostFull {
                used,
                limit,
                free: is_free_plan(s.plan_code.as_ref()),
            });
        }
    }
    out
}

pub fn gb(bytes: u64, decimals: usize) -> String {
    let scale = 10f64.powi(decimals as i32);
    let rounded = (bytes as f64 / (1u64 << 30) as f64 * scale).round() / scale;
    let text = format!("{rounded:.decimals$}");
    match text.strip_suffix(".0") {
        Some(whole) => whole.to_owned(),
        None => text,
    }
}

#[cfg(test)]
mod tests;
