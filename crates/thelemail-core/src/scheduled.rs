use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;
use thelemail_store::counts::{self as stored, CountRow};

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::scheduled::{self, ScheduledSend};
use crate::{Core, CoreEvent};

const SCOPE: &str = "scheduled";

#[derive(Default)]
pub struct Scheduled {
    store: Store<Vec<ScheduledSend>>,
    cached: Mutex<HashMap<String, u64>>,
}

impl Scheduled {
    pub fn get(&self, account_id: &str) -> Resource<Vec<ScheduledSend>, ApiError> {
        self.store.get(account_id)
    }

    pub fn count(&self, account_id: &str) -> Option<u64> {
        match self.store.data(account_id) {
            Some(items) => Some(items.len() as u64),
            None => self
                .cached
                .lock()
                .expect("scheduled cache")
                .get(account_id)
                .copied(),
        }
    }

    pub(crate) fn is_started(&self, account_id: &str) -> bool {
        self.store.is_started(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
        self.cached
            .lock()
            .expect("scheduled cache")
            .remove(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
        self.cached.lock().expect("scheduled cache").clear();
    }
}

pub(crate) fn soonest_first(mut items: Vec<ScheduledSend>) -> Vec<ScheduledSend> {
    items.sort_by_key(|item| {
        item.scheduled_at
            .parse::<jiff::Timestamp>()
            .map_or((1, jiff::Timestamp::MAX), |at| (0, at))
    });
    items
}

pub fn restore(core: &Core, account_id: &str, rows: &[CountRow]) {
    let Some(row) = rows.iter().find(|r| r.scope == SCOPE) else {
        return;
    };
    core.scheduled()
        .cached
        .lock()
        .expect("scheduled cache")
        .insert(account_id.to_owned(), row.total);
    core.emit(CoreEvent::ScheduledChanged {
        account_id: account_id.to_owned(),
    });
}

fn persist(core: &Core, account_id: &str, count: u64) {
    let now = crate::mirror::now_iso();
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::replace(conn, &[SCOPE], &[CountRow::new(SCOPE, count, 0)], &now)
            .map_err(|e| e.to_string())
    }) {
        tracing::debug!("scheduled: count not saved for {account_id}: {err}");
    }
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .scheduled()
        .store
        .load(account_id, || async {
            scheduled::list(core.api(), account_id)
                .await
                .map(|list| soonest_first(list.items))
        })
        .await;
    if !matches!(loaded, Some(Loaded::Changed)) {
        return;
    }
    let value = core.scheduled().get(account_id);
    if value.error().is_none()
        && let Some(count) = value.data().map(|items| items.len() as u64)
    {
        let saving = core.clone();
        let id = account_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || persist(&saving, &id, count)).await;
    }
    core.emit(CoreEvent::ScheduledChanged {
        account_id: account_id.to_owned(),
    });
}

pub fn refresh(core: &Arc<Core>, account_id: &str) {
    if !core.scheduled().is_started(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move { load(&core, &account_id).await });
}

#[cfg(test)]
mod tests;
