use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Core;
use crate::api::ApiError;
use crate::api::me::{LifecycleInfo, LifecycleStage, Me};
use crate::session::{self, Unlock};

const RECOVERY_EXEMPT: [&str; 4] = ["recovery", "billing", "lifecycle", "deletion-pending"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Active,
    Grace,
    Expired,
    Suspended,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub deletion_pending: bool,
    pub stage: Stage,
    pub entitled: Option<bool>,
    pub recovery_enabled: Option<bool>,
    pub mail_only: bool,
}

impl Verdict {
    pub fn of(me: &Me, entitled: Option<bool>) -> Self {
        Self {
            deletion_pending: me.deletion.is_some(),
            stage: derive_stage(me.lifecycle.as_ref()),
            entitled,
            recovery_enabled: me.recovery_enabled,
            mail_only: me.product_keys_active,
        }
    }
}

pub fn derive_stage(info: Option<&LifecycleInfo>) -> Stage {
    let Some(info) = info else {
        return Stage::Active;
    };
    match info.stage {
        LifecycleStage::Grace if info.expiry_screen_shown => Stage::Grace,
        LifecycleStage::Grace => Stage::Expired,
        LifecycleStage::Suspended | LifecycleStage::PendingDeletion => Stage::Suspended,
        _ => Stage::Active,
    }
}

fn is_under(pathname: &str, base: &str) -> bool {
    pathname == base
        || pathname
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn recovery_path(slot: u8) -> String {
    format!("/u/{slot}/recovery")
}

pub fn recovery_gate_target(
    pathname: &str,
    search: &str,
    slot: u8,
    recovery_enabled: Option<bool>,
) -> Option<String> {
    let base = format!("/u/{slot}");
    if recovery_enabled == Some(true) && is_under(pathname, &recovery_path(slot)) {
        return Some(format!("{base}/mail/inbox"));
    }
    if recovery_enabled != Some(false) {
        return None;
    }
    if RECOVERY_EXEMPT
        .iter()
        .any(|seg| is_under(pathname, &format!("{base}/{seg}")))
    {
        return None;
    }
    let back = if pathname == base || pathname == format!("{base}/") {
        String::new()
    } else {
        format!("{pathname}{search}")
    };
    if back.is_empty() {
        Some(recovery_path(slot))
    } else {
        Some(format!(
            "{}?redirect={}",
            recovery_path(slot),
            encode_uri_component(&back)
        ))
    }
}

pub fn decide(verdict: &Verdict, slot: u8, pathname: &str, search: &str) -> Option<String> {
    let base = format!("/u/{slot}");
    let pending = format!("{base}/deletion-pending");
    if verdict.deletion_pending {
        return (pathname != pending).then_some(pending);
    }
    if pathname == pending {
        return Some(format!("{base}/mail/inbox"));
    }
    let in_billing = pathname.starts_with(&format!("{base}/billing"));
    let escapable = in_billing || pathname.starts_with(&format!("{base}/lifecycle"));
    let stage = verdict.stage;
    if stage == Stage::Suspended && !escapable {
        return Some(format!("{base}/lifecycle/suspended"));
    }
    if stage == Stage::Expired && !escapable {
        return Some(format!("{base}/lifecycle/expired"));
    }
    if pathname.starts_with(&format!("{base}/lifecycle/restore"))
        && verdict.entitled == Some(true)
        && stage == Stage::Active
    {
        return Some(format!("{base}/mail/inbox"));
    }
    let in_downgrade = pathname.starts_with(&format!("{base}/lifecycle/downgrade"));
    if verdict.entitled == Some(false) && stage == Stage::Active && !in_billing && !in_downgrade {
        return Some(format!("{base}/billing/choose"));
    }
    if verdict.mail_only {
        return None;
    }
    recovery_gate_target(pathname, search, slot, verdict.recovery_enabled)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ready(Verdict),
    SignIn,
    Forgotten,
    Unreachable,
}

pub async fn check(core: &Arc<Core>, account_id: &str) -> Outcome {
    match session::ensure_unlocked(core, account_id).await {
        Unlock::Open => {}
        Unlock::Unreachable => return Outcome::Unreachable,
        Unlock::Refused => {
            let known = crate::keystore::status(core)
                .accounts
                .iter()
                .any(|a| a.account_id == account_id);
            if !known {
                core.accounts().remove(account_id);
                return Outcome::Forgotten;
            }
            return Outcome::SignIn;
        }
    }
    match core.auth().fresh(core.net(), account_id).await {
        Ok(_) => {}
        Err(ApiError::SessionLost) => return Outcome::SignIn,
        Err(_) => return Outcome::Unreachable,
    }
    if core.account().profile(account_id).data().is_none() {
        crate::account::load_profile(core, account_id).await;
    }
    let profile = core.account().profile(account_id);
    let Some(me) = profile.data() else {
        return Outcome::Unreachable;
    };
    core.accounts().set_email(account_id, &me.email);
    let entitled = if me.deletion.is_some() {
        None
    } else {
        if core.account().subscription(account_id).data().is_none() {
            crate::account::load_billing(core, account_id).await;
        }
        core.account()
            .subscription(account_id)
            .data()
            .map(|s| s.entitled)
    };
    let verdict = Verdict::of(me, entitled);
    core.accounts().set_verdict(account_id, verdict.clone());
    Outcome::Ready(verdict)
}

pub fn encode_uri_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests;
