use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::messages::{self, MailboxCounts};
use crate::{Core, CoreEvent, keystore};

pub const FRESH: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Syncing,
    Locked,
    Expired,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Probe {
    #[default]
    Idle,
    Pending,
    Ok,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub unlocked: bool,
    pub restorable: bool,
    pub session_lost: bool,
    pub probe: Probe,
    pub counts_loaded: bool,
}

pub fn readiness_of(f: &Facts) -> Readiness {
    if !f.unlocked && !f.restorable {
        return Readiness::Locked;
    }
    if f.session_lost {
        return Readiness::Expired;
    }
    if f.probe == Probe::Failed {
        return Readiness::Unavailable;
    }
    if f.probe == Probe::Pending || !f.counts_loaded {
        return Readiness::Syncing;
    }
    Readiness::Ready
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountState {
    pub account_id: String,
    pub readiness: Readiness,
    pub counts: Option<MailboxCounts>,
}

#[derive(Default)]
struct Entry {
    probe: Probe,
    checked_at: Option<Instant>,
    counts: Option<MailboxCounts>,
}

#[derive(Default)]
pub struct Tracker {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Tracker {
    fn with<T>(&self, f: impl FnOnce(&mut HashMap<String, Entry>) -> T) -> T {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        f(&mut entries)
    }

    pub fn probe_of(&self, account_id: &str) -> Probe {
        self.with(|e| e.get(account_id).map(|e| e.probe).unwrap_or_default())
    }

    pub fn counts(&self, account_id: &str) -> Option<MailboxCounts> {
        self.with(|e| e.get(account_id).and_then(|e| e.counts.clone()))
    }

    pub fn is_due(&self, account_id: &str, now: Instant, force: bool) -> bool {
        if force {
            return true;
        }
        self.with(|e| match e.get(account_id) {
            Some(Entry {
                probe: Probe::Ok,
                checked_at: Some(at),
                ..
            }) => now.saturating_duration_since(*at) > FRESH,
            _ => true,
        })
    }

    fn begin(&self, account_id: &str) -> bool {
        self.with(|e| {
            let entry = e.entry(account_id.to_owned()).or_default();
            if entry.probe == Probe::Pending {
                return false;
            }
            entry.probe = Probe::Pending;
            true
        })
    }

    fn settle(&self, account_id: &str, outcome: Option<Result<MailboxCounts, ()>>, now: Instant) {
        self.with(|e| {
            let entry = e.entry(account_id.to_owned()).or_default();
            match outcome {
                None => entry.probe = Probe::Idle,
                Some(Ok(counts)) => {
                    entry.probe = Probe::Ok;
                    entry.checked_at = Some(now);
                    entry.counts = Some(counts);
                }
                Some(Err(())) => entry.probe = Probe::Failed,
            }
        })
    }

    pub fn set_counts(&self, account_id: &str, counts: MailboxCounts) {
        self.with(|e| e.entry(account_id.to_owned()).or_default().counts = Some(counts));
    }

    pub fn forget(&self, account_id: &str) {
        self.with(|e| e.remove(account_id));
    }

    pub fn forget_all(&self) {
        self.with(HashMap::clear);
    }
}

pub fn states(core: &Core) -> Vec<AccountState> {
    let status = keystore::status(core);
    core.accounts()
        .list()
        .into_iter()
        .map(|record| {
            let id = record.account_id;
            let key = status.accounts.iter().find(|a| a.account_id == id);
            let counts = core.readiness().counts(&id);
            let facts = Facts {
                unlocked: key.is_some_and(|k| k.unlocked),
                restorable: key.is_some_and(|k| k.has_persistent),
                session_lost: core.auth().is_lost(&id),
                probe: core.readiness().probe_of(&id),
                counts_loaded: counts.is_some(),
            };
            AccountState {
                readiness: readiness_of(&facts),
                account_id: id,
                counts,
            }
        })
        .collect()
}

pub async fn probe(core: &Arc<Core>, account_ids: Vec<String>, force: bool) {
    let now = Instant::now();
    let due: Vec<String> = account_ids
        .into_iter()
        .filter(|id| core.readiness().is_due(id, now, force))
        .collect();
    if due.is_empty() {
        return;
    }
    let status = {
        let core = core.clone();
        tokio::task::spawn_blocking(move || keystore::status(&core))
            .await
            .ok()
    };
    let runs = due.into_iter().map(|id| {
        let openable = status.as_ref().is_some_and(|s| {
            s.accounts
                .iter()
                .any(|a| a.account_id == id && (a.unlocked || a.has_persistent))
        });
        probe_one(core, id, openable)
    });
    futures_util::future::join_all(runs).await;
}

async fn probe_one(core: &Arc<Core>, account_id: String, openable: bool) {
    if core.auth().is_lost(&account_id) || !openable {
        return;
    }
    if !core.readiness().begin(&account_id) {
        return;
    }
    core.emit(CoreEvent::ReadinessChanged {
        account_id: account_id.clone(),
    });
    let fresh = core.auth().fresh(core.net(), &account_id).await;
    let outcome = if core.auth().is_lost(&account_id) {
        None
    } else if fresh.is_err() {
        Some(Err(()))
    } else {
        Some(
            messages::counts(core.api(), &account_id)
                .await
                .map_err(|_| ()),
        )
    };
    core.readiness()
        .settle(&account_id, outcome, Instant::now());
    core.emit(CoreEvent::ReadinessChanged { account_id });
}

#[cfg(test)]
mod tests;
