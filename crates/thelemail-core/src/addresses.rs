use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::addresses::{self, AliasMember, SharedAlias, WireAddress};
use crate::compose::identities::AccountAddress;
use crate::{Core, CoreEvent};

#[derive(Default)]
pub struct Addresses {
    store: Store<Vec<AccountAddress>>,
    members: Mutex<HashMap<String, HashMap<String, Vec<AliasMember>>>>,
}

impl Addresses {
    pub fn get(&self, account_id: &str) -> Resource<Vec<AccountAddress>, ApiError> {
        self.store.get(account_id)
    }

    pub fn alias_member(
        &self,
        account_id: &str,
        alias_id: &str,
        member_account_id: &str,
    ) -> Option<AliasMember> {
        self.members
            .lock()
            .expect("alias members")
            .get(account_id)?
            .get(alias_id)?
            .iter()
            .find(|m| m.account_id == member_account_id)
            .cloned()
    }

    fn keep_members(&self, account_id: &str, shared: &[SharedAlias]) {
        let members = shared
            .iter()
            .map(|a| (a.id.clone(), a.members.clone()))
            .collect();
        self.members
            .lock()
            .expect("alias members")
            .insert(account_id.to_owned(), members);
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
        self.members
            .lock()
            .expect("alias members")
            .remove(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
        self.members.lock().expect("alias members").clear();
    }
}

pub(crate) fn merge(
    account_id: &str,
    own: Vec<WireAddress>,
    shared: Vec<SharedAlias>,
) -> Vec<AccountAddress> {
    own.into_iter()
        .map(|a| AccountAddress {
            id: a.id,
            account_id: a.account_id,
            email: a.email,
            local_part: a.local_part,
            custom_domain_id: a.custom_domain_id,
            name: a.name,
            shared: a.shared,
            is_primary: a.is_primary,
            shared_alias_id: a.shared_alias_id,
            suspended: a.suspended,
        })
        .chain(shared.into_iter().map(|a| AccountAddress {
            id: a.address_id,
            account_id: account_id.to_owned(),
            email: a.email,
            local_part: a.local_part,
            custom_domain_id: a.custom_domain_id,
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
            let shared = shared.unwrap_or_default();
            core.addresses().keep_members(account_id, &shared);
            Ok(merge(account_id, own?, shared))
        })
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::AddressesChanged {
            account_id: account_id.to_owned(),
        });
    }
    if let Some(list) = core.addresses().get(account_id).data() {
        crate::uid_sync::spawn(core, account_id, list);
    }
}

pub mod model;

#[cfg(test)]
mod tests;
