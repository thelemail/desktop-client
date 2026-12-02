use std::sync::Arc;

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::addresses::{self, SharedAlias, WireAddress};
use crate::compose::identities::AccountAddress;
use crate::{Core, CoreEvent};

#[derive(Default)]
pub struct Addresses {
    store: Store<Vec<AccountAddress>>,
}

impl Addresses {
    pub fn get(&self, account_id: &str) -> Resource<Vec<AccountAddress>, ApiError> {
        self.store.get(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
    }
}

pub(crate) fn merge(own: Vec<WireAddress>, shared: Vec<SharedAlias>) -> Vec<AccountAddress> {
    own.into_iter()
        .map(|a| AccountAddress {
            id: a.id,
            email: a.email,
            name: a.name,
            shared: a.shared,
            is_primary: a.is_primary,
            shared_alias_id: a.shared_alias_id,
            suspended: a.suspended,
        })
        .chain(shared.into_iter().map(|a| AccountAddress {
            id: a.address_id,
            email: a.email,
            name: Some(a.name),
            shared: true,
            is_primary: false,
            shared_alias_id: Some(a.id),
            suspended: a.suspended,
        }))
        .collect()
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .addresses()
        .store
        .load(account_id, || async {
            let (own, shared) = tokio::join!(
                addresses::list(core.api(), account_id),
                addresses::list_shared(core.api(), account_id),
            );
            Ok(merge(own?, shared.unwrap_or_default()))
        })
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::AddressesChanged {
            account_id: account_id.to_owned(),
        });
    }
}

#[cfg(test)]
mod tests;
