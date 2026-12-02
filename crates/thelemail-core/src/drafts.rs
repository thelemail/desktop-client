pub mod bundle;
pub mod doc;
pub mod pending;
pub mod row;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;

use self::row::{DraftRow, draft_row, draft_row_from_doc};
use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::drafts::{self as api, DraftPage};
use crate::{Core, CoreEvent};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftList {
    pub rows: Vec<DraftRow>,
    pub next_cursor: Option<String>,
}

#[derive(Default)]
pub struct Drafts {
    store: Store<DraftList>,
    removed: Mutex<HashMap<String, HashSet<String>>>,
    open: Mutex<HashMap<String, HashSet<String>>>,
    more: Mutex<HashSet<String>>,
}

impl Drafts {
    pub fn get(&self, account_id: &str) -> Resource<DraftList, ApiError> {
        self.store.get(account_id)
    }

    pub(crate) fn is_started(&self, account_id: &str) -> bool {
        self.store.is_started(account_id)
    }

    pub fn for_source(
        &self,
        account_id: &str,
        message_id: &str,
        forward: bool,
    ) -> Option<DraftRow> {
        self.store
            .data(account_id)?
            .rows
            .into_iter()
            .find(|r| r.replies_to(message_id, forward))
    }

    pub fn loading_more(&self, account_id: &str) -> bool {
        self.more.lock().expect("drafts more").contains(account_id)
    }

    pub fn claim(&self, account_id: &str, draft_id: &str) {
        self.open
            .lock()
            .expect("drafts open")
            .entry(account_id.to_owned())
            .or_default()
            .insert(draft_id.to_owned());
    }

    pub fn release(&self, account_id: &str, draft_id: &str) {
        if let Some(ids) = self.open.lock().expect("drafts open").get_mut(account_id) {
            ids.remove(draft_id);
        }
    }

    pub fn is_open(&self, account_id: &str, draft_id: &str) -> bool {
        self.open
            .lock()
            .expect("drafts open")
            .get(account_id)
            .is_some_and(|ids| ids.contains(draft_id))
    }

    fn removed(&self, account_id: &str) -> HashSet<String> {
        self.removed
            .lock()
            .expect("drafts removed")
            .get(account_id)
            .cloned()
            .unwrap_or_default()
    }

    fn mark_removed(&self, account_id: &str, draft_id: &str, removed: bool) {
        let mut all = self.removed.lock().expect("drafts removed");
        let ids = all.entry(account_id.to_owned()).or_default();
        if removed {
            ids.insert(draft_id.to_owned());
        } else {
            ids.remove(draft_id);
        }
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
        self.removed
            .lock()
            .expect("drafts removed")
            .remove(account_id);
        self.more.lock().expect("drafts more").remove(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
        self.removed.lock().expect("drafts removed").clear();
        self.more.lock().expect("drafts more").clear();
    }
}

fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::DraftsChanged {
        account_id: account_id.to_owned(),
    });
}

fn merge_rows(
    server: Vec<DraftRow>,
    local: Vec<DraftRow>,
    removed: &HashSet<String>,
) -> Vec<DraftRow> {
    let local_ids: HashSet<&str> = local.iter().map(|r| r.id.as_str()).collect();
    let mut rows: Vec<DraftRow> = local
        .iter()
        .filter(|r| !removed.contains(&r.id))
        .cloned()
        .collect();
    rows.extend(
        server
            .into_iter()
            .filter(|r| !removed.contains(&r.id) && !local_ids.contains(r.id.as_str())),
    );
    rows
}

async fn decrypt_page(core: &Arc<Core>, account_id: &str, page: DraftPage) -> Vec<DraftRow> {
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        page.items
            .iter()
            .map(|item| draft_row(worker.keystore(), &account, item))
            .collect()
    })
    .await
    .unwrap_or_default()
}

async fn local_rows(core: &Arc<Core>, account_id: &str) -> Vec<DraftRow> {
    let worker = core.clone();
    let account = account_id.to_owned();
    let waiting = tokio::task::spawn_blocking(move || pending::all(&worker, &account))
        .await
        .unwrap_or_default();
    waiting
        .iter()
        .map(|d| draft_row_from_doc(&d.draft_id, &d.doc, d.revision / 1000, true))
        .collect()
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    pending::recover(core, account_id).await;
    let loaded = core
        .drafts()
        .store
        .load(account_id, || async {
            let page = api::list(core.api(), account_id, None).await?;
            let next_cursor = page.next_cursor.clone();
            let server = decrypt_page(core, account_id, page).await;
            let local = local_rows(core, account_id).await;
            let removed = core.drafts().removed(account_id);
            Ok(DraftList {
                rows: merge_rows(server, local, &removed),
                next_cursor,
            })
        })
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        changed(core, account_id);
    }
}

pub fn refresh(core: &Arc<Core>, account_id: &str) {
    if !core.drafts().is_started(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move { load(&core, &account_id).await });
}

pub fn reopen(core: &Arc<Core>, account_id: &str) {
    let store = &core.drafts().store;
    let unreadable = store
        .data(account_id)
        .is_some_and(|list| list.rows.iter().any(|r| r.unreadable));
    if unreadable || store.is_running(account_id) {
        refresh(core, account_id);
    }
}

pub async fn load_more(core: &Arc<Core>, account_id: &str) -> Result<(), ApiError> {
    let Some(cursor) = core
        .drafts()
        .store
        .data(account_id)
        .and_then(|l| l.next_cursor)
    else {
        return Ok(());
    };
    if !core
        .drafts()
        .more
        .lock()
        .expect("drafts more")
        .insert(account_id.to_owned())
    {
        return Ok(());
    }
    changed(core, account_id);
    let result = api::list(core.api(), account_id, Some(&cursor)).await;
    let outcome = match result {
        Ok(page) => {
            let next_cursor = page.next_cursor.clone();
            let rows = decrypt_page(core, account_id, page).await;
            let removed = core.drafts().removed(account_id);
            core.drafts().store.update(account_id, |list| {
                if list.next_cursor.as_deref() != Some(cursor.as_str()) {
                    return;
                }
                let seen: HashSet<String> = list.rows.iter().map(|r| r.id.clone()).collect();
                list.rows.extend(
                    rows.into_iter()
                        .filter(|r| !seen.contains(&r.id) && !removed.contains(&r.id)),
                );
                list.next_cursor = next_cursor;
            });
            Ok(())
        }
        Err(err) => Err(err),
    };
    core.drafts()
        .more
        .lock()
        .expect("drafts more")
        .remove(account_id);
    changed(core, account_id);
    outcome
}

pub fn upsert_local(core: &Arc<Core>, account_id: &str, row: DraftRow) {
    if core.drafts().removed(account_id).contains(&row.id) {
        return;
    }
    let mut fresh = false;
    let updated = core.drafts().store.update(account_id, |list| {
        fresh = !list.rows.iter().any(|r| r.id == row.id);
        list.rows.retain(|r| r.id != row.id);
        list.rows.insert(0, row.clone());
    });
    if fresh {
        crate::counts::refresh(core, account_id);
    }
    if updated {
        changed(core, account_id);
    }
}

pub fn row_from_doc(draft_id: &str, doc: &doc::DraftDoc, local: bool) -> DraftRow {
    draft_row_from_doc(
        draft_id,
        doc,
        jiff::Timestamp::now().as_millisecond(),
        local,
    )
}

pub async fn discard(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
) -> Result<(), doc::DraftError> {
    let drafts = core.drafts();
    drafts.mark_removed(account_id, draft_id, true);
    if drafts
        .store
        .update(account_id, |list| list.rows.retain(|r| r.id != draft_id))
    {
        changed(core, account_id);
    }
    let worker = core.clone();
    let account = account_id.to_owned();
    let id = draft_id.to_owned();
    let _ = tokio::task::spawn_blocking(move || pending::forget(&worker, &account, &id)).await;
    match api::delete(core.api(), account_id, draft_id).await {
        Ok(()) => {
            crate::counts::refresh(core, account_id);
            Ok(())
        }
        Err(err) if err.status() == Some(404) => {
            crate::counts::refresh(core, account_id);
            Ok(())
        }
        Err(err) => {
            drafts.mark_removed(account_id, draft_id, false);
            refresh(core, account_id);
            Err(err.into())
        }
    }
}

#[cfg(test)]
mod tests;
