pub mod account;
pub mod account_keys;
pub mod accounts;
pub mod addresses;
pub mod alerts;
pub mod api;
pub mod attachment_text;
pub mod attachments;
pub mod avatars;
pub mod boot;
pub mod collections;
pub mod compose;
pub mod confirmations;
pub mod contact_keys;
pub mod counts;
pub mod credential_migration;
pub mod deadline;
pub mod deletion;
pub mod directory;
pub mod domains;
pub mod dpop;
pub mod drafts;
pub mod guard;
pub mod ids;
pub mod import;
pub mod keychain;
pub mod keystore;
pub mod lifecycle;
pub mod links;
pub mod mailbox;
pub mod members;
#[cfg(test)]
pub(crate) mod migration_server;
pub mod mirror;
pub mod net;
pub mod notify;
pub mod ocr_text;
#[cfg(test)]
pub(crate) mod opaque_server;
pub mod passkeys;
pub mod password;
pub mod paths;
pub mod policy;
pub mod postquantum;
pub mod presence;
pub mod productkeys;
pub mod proof;
pub mod readiness;
pub mod realtime;
pub mod recipient;
pub mod recovery;
pub mod register;
pub mod scheduled;
pub mod search;
pub mod search_index;
pub mod search_share;
pub mod security;
pub mod semantic;
pub mod send;
pub mod sender;
pub mod session;
pub mod settings;
pub mod shell;
pub mod signin;
#[cfg(test)]
pub(crate) mod stub;
mod successor;
pub mod time_presets;
pub mod trust;
pub mod uid_sync;
pub mod updates;
pub mod webview_import;

use std::sync::Arc;

use thelemail_api::{ApiConfig, Net, TransportError};
use thelemail_keystore::{Broadcast, Keystore};
use tokio::sync::{Semaphore, broadcast};

use crate::account::Account;
use crate::accounts::Accounts;
use crate::addresses::Addresses;
use crate::api::{Api, Auth};
use crate::attachments::Attachments;
use crate::avatars::Avatars;
use crate::collections::Collections;
use crate::compose::contacts::Contacts;
use crate::counts::Counts;
use crate::directory::tlog::Log;
use crate::domains::store::Domains;
use crate::drafts::Drafts;
use crate::keystore::PersistentHalves;
use crate::mailbox::Mailbox;
use crate::mirror::Mirror;
use crate::readiness::Tracker;
use crate::realtime::Realtime;
use crate::scheduled::Scheduled;
use crate::settings::Settings;

#[derive(Debug, Clone)]
pub enum CoreEvent {
    Keystore(Broadcast),
    MirrorChanged {
        account_id: String,
        arrived: usize,
    },
    MirrorProgress(mirror::SyncProgress),
    MirrorError {
        account_id: String,
        scope: Option<String>,
        error: String,
    },
    SessionLost {
        account_id: String,
    },
    AccountHeadRefused {
        account_id: String,
    },
    ProfileChanged {
        account_id: String,
    },
    SettingsChanged {
        account_id: String,
    },
    BillingChanged {
        account_id: String,
    },
    RealtimeState {
        account_id: String,
        open: bool,
    },
    Hint(realtime::Hint),
    RealtimeResync {
        account_id: String,
        full: bool,
    },
    NotificationOpened(notify::NotificationTarget),
    NotifyStatus(notify::NotifyStatus),
    AvatarsChanged {
        account_id: String,
    },
    TrustChanged {
        account_id: String,
        ids: Vec<String>,
    },
    ReadinessChanged {
        account_id: String,
    },
    CountsChanged {
        account_id: String,
    },
    DraftsChanged {
        account_id: String,
    },
    AddressesChanged {
        account_id: String,
    },
    DomainsChanged {
        account_id: String,
    },
    MembersChanged {
        account_id: String,
    },
    ContactsChanged {
        account_id: String,
    },
    ScheduledChanged {
        account_id: String,
    },
    CollectionsChanged {
        account_id: String,
    },
    MailboxChanged {
        account_id: String,
    },
    ClientUpdateRequired,
    PolicyChanged,
}

pub struct Core {
    net: Net,
    auth: Auth,
    account: Account,
    accounts: Accounts,
    keystore: Keystore,
    halves: PersistentHalves,
    mirror: Mirror,
    realtime: Realtime,
    settings: Settings,
    avatars: Avatars,
    attachments: Attachments,
    readiness: Tracker,
    counts: Counts,
    drafts: Drafts,
    addresses: Addresses,
    domains: Domains,
    members: members::Members,
    contacts: Contacts,
    scheduled: Scheduled,
    collections: Collections,
    mailbox: Mailbox,
    search: search::Search,
    imports: import::Imports,
    uploads: Semaphore,
    policy: policy::Policy,
    log: Log,
    credentials: credential_migration::Journal,
    passkeys: passkeys::Known,
    events: broadcast::Sender<CoreEvent>,
}

impl Core {
    pub fn new(config: ApiConfig) -> Result<Arc<Self>, TransportError> {
        Ok(Arc::new(Self::with_net(Net::new(config)?)))
    }

    pub(crate) fn with_net(net: Net) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            net,
            auth: Auth::new(events.clone()),
            account: Account::default(),
            accounts: Accounts::load(accounts_path()),
            keystore: Keystore::new(),
            halves: PersistentHalves::default(),
            mirror: Mirror::default(),
            realtime: Realtime::default(),
            settings: Settings::load(paths::data_root().join("settings.json")),
            avatars: Avatars::default(),
            attachments: Attachments::default(),
            readiness: Tracker::default(),
            counts: Counts::default(),
            drafts: Drafts::default(),
            addresses: Addresses::default(),
            domains: Domains::default(),
            members: members::Members::default(),
            contacts: Contacts::default(),
            scheduled: Scheduled::default(),
            collections: Collections::default(),
            mailbox: Mailbox::default(),
            search: search::Search::default(),
            imports: import::Imports::default(),
            uploads: Semaphore::new(thelemail_api::MAX_OPEN_UPLOADS),
            policy: open_policy(),
            log: open_log(),
            credentials: credential_migration::Journal::default(),
            passkeys: passkeys::Known::load(accounts_path().with_file_name("passkeys.json")),
            events,
        }
    }

    pub fn net(&self) -> &Net {
        &self.net
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    pub fn accounts(&self) -> &Accounts {
        &self.accounts
    }

    pub fn imports(&self) -> &import::Imports {
        &self.imports
    }

    pub fn api(&self) -> Api<'_> {
        Api::new(&self.net, &self.auth)
    }

    pub(crate) fn upload_permits(&self) -> &Semaphore {
        &self.uploads
    }

    pub fn keystore(&self) -> &Keystore {
        &self.keystore
    }

    pub fn policy(&self) -> &policy::Policy {
        &self.policy
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    pub(crate) fn credentials(&self) -> &credential_migration::Journal {
        &self.credentials
    }

    pub(crate) fn passkeys(&self) -> &passkeys::Known {
        &self.passkeys
    }

    pub fn mirror(&self) -> &Mirror {
        &self.mirror
    }

    pub fn realtime(&self) -> &Realtime {
        &self.realtime
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn avatars(&self) -> &Avatars {
        &self.avatars
    }

    pub fn attachments(&self) -> &Attachments {
        &self.attachments
    }

    pub fn readiness(&self) -> &Tracker {
        &self.readiness
    }

    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    pub fn drafts(&self) -> &Drafts {
        &self.drafts
    }

    pub fn addresses(&self) -> &Addresses {
        &self.addresses
    }

    pub fn domains(&self) -> &Domains {
        &self.domains
    }

    pub fn members(&self) -> &members::Members {
        &self.members
    }

    pub fn contacts(&self) -> &Contacts {
        &self.contacts
    }

    pub fn scheduled(&self) -> &Scheduled {
        &self.scheduled
    }

    pub fn collections(&self) -> &Collections {
        &self.collections
    }

    pub fn mailbox(&self) -> &Mailbox {
        &self.mailbox
    }

    pub fn search(&self) -> &search::Search {
        &self.search
    }

    pub fn shutdown(&self) {
        crate::search_share::halt_all(self);
        self.realtime.close_all();
        self.mirror.shutdown();
    }

    pub(crate) fn halves(&self) -> &PersistentHalves {
        &self.halves
    }

    pub fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.events.subscribe()
    }

    pub(crate) fn emit(&self, event: CoreEvent) {
        let _ = self.events.send(event);
    }

    pub fn start(self: &Arc<Self>) {
        avatars::start(self);
        tokio::spawn(policy::keep_refreshed(self.clone()));
        if let Some(mut lifecycle) = self.auth.take_lifecycle() {
            let core = self.clone();
            tokio::spawn(async move {
                while let Some(account_id) = lifecycle.recv().await {
                    tokio::join!(
                        account::load_profile(&core, &account_id),
                        account::load_billing(&core, &account_id),
                    );
                }
            });
        }
        let core = self.clone();
        let mut events = core.keystore.subscribe();
        tokio::spawn(async move {
            loop {
                let event = match events.recv().await {
                    Ok(event) => event,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                core.relay(event);
            }
        });
    }

    fn relay(self: &Arc<Self>, event: Broadcast) {
        match &event {
            Broadcast::AccountKeysChanged {
                account_id,
                changed: true,
                ..
            } => {
                let core = self.clone();
                let id = account_id.clone();
                tokio::task::spawn_blocking(move || {
                    keystore::save_key_history(&core, &id);
                    keystore::rewrap_persisted(&core, &id);
                });
                tokio::spawn(mirror::retry_undecryptable(
                    self.clone(),
                    account_id.clone(),
                ));
                tokio::spawn(mailbox::reopen_sealed(self.clone(), account_id.clone()));
                drafts::reopen(self, account_id);
                scheduled::reopen(self, account_id);
                collections::reopen(self, account_id);
            }
            Broadcast::Locked { account_id, .. } => {
                self.avatars.forget(account_id);
                self.attachments.forget(account_id);
            }
            Broadcast::Cleared { account_id } => {
                self.avatars.forget(account_id);
                self.attachments.forget(account_id);
                self.account.forget(account_id);
                self.readiness.forget(account_id);
                self.counts.forget(account_id);
                self.drafts.forget(account_id);
                self.addresses.forget(account_id);
                self.domains.forget(account_id);
                self.members.forget(account_id);
                self.contacts.forget(account_id);
                self.scheduled.forget(account_id);
                self.collections.forget(account_id);
                self.mailbox.forget(account_id);
                self.search.forget(account_id);
                self.imports.forget(account_id);
            }
            Broadcast::ClearedAll => {
                self.avatars.forget_all();
                self.attachments.forget_all();
                self.account.forget_all();
                self.readiness.forget_all();
                self.counts.forget_all();
                self.drafts.forget_all();
                self.addresses.forget_all();
                self.domains.forget_all();
                self.members.forget_all();
                self.contacts.forget_all();
                self.scheduled.forget_all();
                self.collections.forget_all();
                self.mailbox.forget_all();
                self.search.forget_all();
                self.imports.forget_all();
            }
            Broadcast::VaultChanged { account_id, .. } => {
                let core = self.clone();
                let id = account_id.clone();
                tokio::task::spawn_blocking(move || keystore::save_key_history(&core, &id));
                tokio::spawn(mailbox::reopen_locked(self.clone(), account_id.clone()));
                drafts::reopen(self, account_id);
                scheduled::reopen(self, account_id);
                collections::reopen(self, account_id);
            }
            _ => {}
        }
        let _ = self.events.send(CoreEvent::Keystore(event));
    }
}

#[cfg(not(test))]
fn accounts_path() -> std::path::PathBuf {
    paths::data_root().join("accounts.json")
}

#[cfg(not(test))]
fn open_policy() -> policy::Policy {
    policy::Policy::new(
        paths::data_root().join("policy.json"),
        directory::roots::policy_anchor(),
        Box::new(policy::Keychain),
        0,
    )
}

#[cfg(test)]
fn open_policy() -> policy::Policy {
    policy::Policy::off()
}

#[cfg(not(test))]
fn open_log() -> Log {
    Log::new(
        directory::tlog::policy(),
        paths::data_root().join("tlog").join("index"),
    )
}

#[cfg(test)]
fn open_log() -> Log {
    let dir = std::env::temp_dir().join(format!("thelemail-log-{}", uuid::Uuid::new_v4()));
    Log::new(None, dir.join("index"))
}

#[cfg(test)]
fn accounts_path() -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("thelemail-core-{}", uuid::Uuid::new_v4()))
        .join("accounts.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "0c0c0c0c-0c0c-4c0c-8c0c-0c0c0c0c0c0c";

    fn core() -> Arc<Core> {
        Core::new(ApiConfig {
            api_base: "https://api.thelemail.test/".parse().unwrap(),
            submission_base: "https://submit.thelemail.test/".parse().unwrap(),
            web_origin: "https://app.thelemail.test".to_owned(),
            log_base: "http://127.0.0.1:9/".parse().unwrap(),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn keystore_events_reach_core_subscribers() {
        let core = core();
        let mut events = core.subscribe();
        core.start();
        tokio::task::yield_now().await;
        core.keystore().clear(ACCOUNT);
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), events.recv())
            .await
            .expect("an event within two seconds")
            .expect("an open channel");
        assert!(matches!(
            event,
            CoreEvent::Keystore(Broadcast::Cleared { ref account_id }) if account_id == ACCOUNT
        ));
    }
}
