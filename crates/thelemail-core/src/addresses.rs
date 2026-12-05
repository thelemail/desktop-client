use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::addresses::{self, AliasMember, SharedAlias, WireAddress};
use crate::api::domains::CustomDomain;
use crate::compose::identities::AccountAddress;
use crate::{Core, CoreEvent};

#[derive(Default)]
pub struct Addresses {
    store: Store<Vec<AccountAddress>>,
    shared: Mutex<HashMap<String, Vec<SharedAlias>>>,
    settings: Store<manage::AddressSettings>,
    signing: Store<Vec<crate::api::delegations::SigningDelegation>>,
    forwarding: Store<Vec<crate::api::read_delegations::ReadDelegation>>,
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
        self.shared
            .lock()
            .expect("shared aliases")
            .get(account_id)?
            .iter()
            .find(|a| a.id == alias_id)?
            .members
            .iter()
            .find(|m| m.account_id == member_account_id)
            .cloned()
    }

    pub fn my_shared_aliases(&self, account_id: &str) -> Vec<SharedAlias> {
        self.shared
            .lock()
            .expect("shared aliases")
            .get(account_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn settings(&self, account_id: &str) -> Resource<manage::AddressSettings, ApiError> {
        self.settings.get(account_id)
    }

    pub(crate) fn keep_domain(&self, account_id: &str, domain: &CustomDomain) -> bool {
        self.settings.update(account_id, |settings| {
            match settings.domains.iter_mut().find(|d| d.id == domain.id) {
                Some(slot) => *slot = domain.clone(),
                None => settings.domains.push(domain.clone()),
            }
        })
    }

    pub(crate) fn drop_domain(&self, account_id: &str, domain_id: &str) -> bool {
        self.settings.update(account_id, |settings| {
            settings.domains.retain(|d| d.id != domain_id);
        })
    }

    fn keep_shared(&self, account_id: &str, shared: &[SharedAlias]) {
        self.shared
            .lock()
            .expect("shared aliases")
            .insert(account_id.to_owned(), shared.to_vec());
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
        self.settings.forget(account_id);
        self.forget_delegates(account_id);
        self.shared
            .lock()
            .expect("shared aliases")
            .remove(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
        self.settings.forget_all();
        self.forget_all_delegates();
        self.shared.lock().expect("shared aliases").clear();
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
            core.addresses().keep_shared(account_id, &shared);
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

pub mod delegates;
pub mod manage;
pub mod model;

#[cfg(test)]
mod tests;
