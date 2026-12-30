use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::guard::Verdict;

pub const MAX_SLOT: u8 = 99;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    pub account_id: String,
    pub slot: u8,
    pub email: String,
    pub added_at: i64,
    pub last_active_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    accounts: Vec<AccountRecord>,
}

pub struct Accounts {
    path: PathBuf,
    records: Mutex<Vec<AccountRecord>>,
    active: Mutex<Option<String>>,
    writing: Mutex<()>,
    deferred: Mutex<HashSet<String>>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

pub fn lowest_free(taken: impl IntoIterator<Item = u8>) -> Option<u8> {
    let taken: Vec<u8> = taken.into_iter().collect();
    (0..=MAX_SLOT).find(|n| !taken.contains(n))
}

impl Accounts {
    pub fn load(path: PathBuf) -> Self {
        let mut records = read(&path).map(|f| f.accounts).unwrap_or_default();
        records.retain(|r| crate::ids::account_id(&r.account_id).is_ok() && r.slot <= MAX_SLOT);
        let mut slots = HashSet::new();
        let mut ids = HashSet::new();
        records.retain(|r| slots.insert(r.slot) && ids.insert(r.account_id.clone()));
        records.sort_by_key(|r| r.slot);
        Self {
            path,
            records: Mutex::new(records),
            active: Mutex::new(None),
            writing: Mutex::new(()),
            deferred: Mutex::new(HashSet::new()),
        }
    }

    pub fn list(&self) -> Vec<AccountRecord> {
        self.records.lock().expect("accounts").clone()
    }

    pub fn is_empty(&self) -> bool {
        self.records.lock().expect("accounts").is_empty()
    }

    pub fn by_slot(&self, slot: u8) -> Option<AccountRecord> {
        self.find(|r| r.slot == slot)
    }

    pub fn by_id(&self, account_id: &str) -> Option<AccountRecord> {
        self.find(|r| r.account_id == account_id)
    }

    pub fn recent(&self) -> Vec<AccountRecord> {
        let mut list = self.list();
        list.sort_by_key(|r| std::cmp::Reverse(r.last_active_at));
        list
    }

    pub fn last_active(&self) -> Option<AccountRecord> {
        self.recent().into_iter().next()
    }

    pub fn allocate_slot(&self) -> Option<u8> {
        lowest_free(
            self.records
                .lock()
                .expect("accounts")
                .iter()
                .map(|r| r.slot),
        )
    }

    pub fn active(&self) -> Option<String> {
        self.active.lock().expect("active account").clone()
    }

    pub fn activate(&self, account_id: &str) {
        *self.active.lock().expect("active account") = Some(account_id.to_owned());
        self.edit(account_id, |r| r.last_active_at = now_ms());
    }

    pub fn add(&self, account_id: &str, email: &str) -> Option<AccountRecord> {
        if let Some(existing) = self.by_id(account_id) {
            if !email.is_empty() && existing.email != email {
                self.edit(account_id, |r| r.email = email.to_owned());
            }
            return self.by_id(account_id);
        }
        let slot = self.allocate_slot()?;
        let now = now_ms();
        let record = AccountRecord {
            account_id: account_id.to_owned(),
            slot,
            email: email.to_owned(),
            added_at: now,
            last_active_at: now,
            verdict: None,
        };
        self.upsert(record.clone());
        Some(record)
    }

    pub fn upsert(&self, record: AccountRecord) {
        {
            let mut records = self.records.lock().expect("accounts");
            records.retain(|r| r.account_id != record.account_id && r.slot != record.slot);
            records.push(record);
            records.sort_by_key(|r| r.slot);
        }
        self.persist();
    }

    pub fn set_verdict(&self, account_id: &str, verdict: Verdict) {
        self.edit(account_id, |r| r.verdict = Some(verdict));
    }

    pub fn defer_recovery(&self, account_id: &str) {
        self.deferred
            .lock()
            .expect("deferred recovery")
            .insert(account_id.to_owned());
    }

    pub fn recovery_deferred(&self, account_id: &str) -> bool {
        self.deferred
            .lock()
            .expect("deferred recovery")
            .contains(account_id)
    }

    pub fn set_email(&self, account_id: &str, email: &str) {
        if email.is_empty() {
            return;
        }
        self.edit(account_id, |r| r.email = email.to_owned());
    }

    pub fn remove(&self, account_id: &str) {
        let removed = {
            let mut records = self.records.lock().expect("accounts");
            let before = records.len();
            records.retain(|r| r.account_id != account_id);
            records.len() != before
        };
        self.deferred
            .lock()
            .expect("deferred recovery")
            .remove(account_id);
        let mut active = self.active.lock().expect("active account");
        if active.as_deref() == Some(account_id) {
            *active = None;
        }
        drop(active);
        if removed {
            self.persist();
        }
    }

    pub fn clear(&self) {
        self.records.lock().expect("accounts").clear();
        *self.active.lock().expect("active account") = None;
        self.persist();
    }

    fn find(&self, matches: impl Fn(&AccountRecord) -> bool) -> Option<AccountRecord> {
        self.records
            .lock()
            .expect("accounts")
            .iter()
            .find(|r| matches(r))
            .cloned()
    }

    fn edit(&self, account_id: &str, change: impl FnOnce(&mut AccountRecord)) {
        let changed = {
            let mut records = self.records.lock().expect("accounts");
            let Some(record) = records.iter_mut().find(|r| r.account_id == account_id) else {
                return;
            };
            let before = record.clone();
            change(record);
            *record != before
        };
        if changed {
            self.persist();
        }
    }

    fn persist(&self) {
        if let Err(err) = self.save() {
            tracing::warn!("accounts: saving failed: {err}");
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let _writing = self.writing.lock().expect("accounts writing");
        let file = File {
            accounts: self.list(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &self.path)
    }
}

fn read(path: &Path) -> Option<File> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!("accounts: reading failed: {err}");
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(file) => Some(file),
        Err(err) => {
            tracing::warn!("accounts: ignoring an unreadable file: {err}");
            None
        }
    }
}

#[cfg(test)]
mod tests;
