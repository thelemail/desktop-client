pub mod bundle;
pub mod doc;

use std::sync::Arc;

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::drafts::{self, DraftPage};
use crate::{Core, CoreEvent};

#[derive(Default)]
pub struct Drafts {
    store: Store<DraftPage>,
}

impl Drafts {
    pub fn get(&self, account_id: &str) -> Resource<DraftPage, ApiError> {
        self.store.get(account_id)
    }

    pub(crate) fn is_started(&self, account_id: &str) -> bool {
        self.store.is_started(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
    }
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .drafts()
        .store
        .load(account_id, || drafts::list(core.api(), account_id, None))
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::DraftsChanged {
            account_id: account_id.to_owned(),
        });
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

#[cfg(test)]
mod tests;
