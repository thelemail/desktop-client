use std::sync::Arc;

use thelemail_keystore::AccountStatus;

use crate::Core;
use crate::accounts::AccountRecord;
use crate::session::{self, Unlock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub accounts: Vec<AccountRecord>,
    pub preferred: Option<AccountRecord>,
    pub remembered: bool,
}

pub fn preferred(records: &[AccountRecord], unlocked: &[String]) -> Option<AccountRecord> {
    let mut ranked = records.to_vec();
    ranked.sort_by_key(|r| std::cmp::Reverse(r.last_active_at));
    ranked
        .iter()
        .find(|r| unlocked.contains(&r.account_id))
        .or_else(|| ranked.first())
        .cloned()
}

fn adopt(core: &Core, status: &[AccountStatus]) {
    for account in status {
        if core.accounts().by_id(&account.account_id).is_none()
            && core
                .accounts()
                .add(&account.account_id, &account.email)
                .is_none()
        {
            tracing::warn!("boot: no free slot for a saved account");
        }
    }
}

fn unlocked(status: &[AccountStatus]) -> Vec<String> {
    status
        .iter()
        .filter(|a| a.unlocked)
        .map(|a| a.account_id.clone())
        .collect()
}

pub fn start(core: &Core) -> Start {
    let status = crate::keystore::status(core).accounts;
    adopt(core, &status);
    let accounts = core.accounts().list();
    let preferred = preferred(&accounts, &unlocked(&status));
    let remembered = preferred.as_ref().is_some_and(|p| {
        p.verdict.is_some()
            && status
                .iter()
                .any(|a| a.account_id == p.account_id && (a.unlocked || a.has_persistent))
    });
    Start {
        accounts,
        preferred,
        remembered,
    }
}

pub async fn run(core: &Arc<Core>) -> Start {
    for record in core.accounts().list() {
        let restoring = core.clone();
        let id = record.account_id.clone();
        let restored = tokio::task::spawn_blocking(move || session::restore(&restoring, &id)).await;
        match restored {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!("boot: could not restore a session: {err}"),
            Err(err) => tracing::warn!("boot: restoring a session failed: {err}"),
        }
    }
    let status = crate::keystore::status(core).accounts;
    adopt(core, &status);
    let locked: Vec<String> = status
        .iter()
        .filter(|a| a.has_persistent && !a.unlocked)
        .map(|a| a.account_id.clone())
        .collect();
    let unlocks = locked.iter().map(|id| session::ensure_unlocked(core, id));
    let opened = futures_util::future::join_all(unlocks).await;
    for unlock in opened.into_iter().filter(|u| *u != Unlock::Open) {
        tracing::info!("boot: a saved account stays locked ({unlock:?})");
    }
    let start = start(core);
    if let Some(preferred) = &start.preferred {
        let id = &preferred.account_id;
        let open = crate::keystore::status(core)
            .accounts
            .iter()
            .any(|a| &a.account_id == id && a.unlocked);
        if open && !core.auth().has_token(id) {
            let _ = core.auth().fresh(core.net(), id).await;
        }
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, slot: u8, last_active_at: i64) -> AccountRecord {
        AccountRecord {
            account_id: id.to_owned(),
            slot,
            email: String::new(),
            added_at: 0,
            last_active_at,
            verdict: None,
        }
    }

    #[test]
    fn the_most_recent_unlocked_account_is_preferred() {
        let records = [record("a", 0, 30), record("b", 1, 20), record("c", 2, 10)];
        let pick = preferred(&records, &["b".into(), "c".into()]).unwrap();
        assert_eq!(pick.account_id, "b");
    }

    #[test]
    fn without_an_unlocked_account_the_most_recent_is_preferred() {
        let records = [record("a", 0, 10), record("b", 1, 20)];
        assert_eq!(preferred(&records, &[]).unwrap().account_id, "b");
        assert_eq!(preferred(&[], &[]), None);
    }
}
