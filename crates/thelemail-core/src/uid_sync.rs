use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use thelemail_keystore::{
    GetPublicKeyResponse, ReformatKeyWithUidsArgs, ReformatKeyWithUidsResponse,
};

use crate::Core;
use crate::api::{ApiError, ErrorCode, keys};
use crate::compose::identities::AccountAddress;

const EXTERNAL: &str = "external";
const INTERNAL_PQ: &str = "internal-pq";

#[derive(Clone)]
struct Rebuilt {
    public_key_armored: String,
    encrypted_private_key: String,
}

type Slot = (String, String);

fn pending() -> &'static Mutex<HashMap<Slot, Rebuilt>> {
    static PENDING: OnceLock<Mutex<HashMap<Slot, Rebuilt>>> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

fn published() -> &'static Mutex<HashSet<Slot>> {
    static PUBLISHED: OnceLock<Mutex<HashSet<Slot>>> = OnceLock::new();
    PUBLISHED.get_or_init(Default::default)
}

fn running() -> &'static Mutex<HashSet<Slot>> {
    static RUNNING: OnceLock<Mutex<HashSet<Slot>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

pub fn personal_emails_primary_first(addresses: &[AccountAddress]) -> Vec<String> {
    let personal = addresses.iter().filter(|a| !a.shared);
    personal
        .clone()
        .filter(|a| a.is_primary)
        .chain(personal.filter(|a| !a.is_primary))
        .map(|a| a.email.clone())
        .collect()
}

fn signature(emails: &[String]) -> String {
    let mut list: Vec<String> = emails
        .iter()
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
        .collect();
    list.sort();
    list.dedup();
    list.join(",")
}

fn key_tag(core: &Core, account_id: &str) -> Option<String> {
    let fingerprint = |key| match key {
        GetPublicKeyResponse::Ok { fingerprint, .. } => Some(hex::encode(fingerprint)),
        _ => None,
    };
    let external = fingerprint(core.keystore().get_public_key(account_id))?;
    let pq = fingerprint(core.keystore().get_pq_public_key(account_id));
    Some(crate::keystore::own_key_tag(&external, pq.as_deref()))
}

pub fn spawn(core: &Arc<Core>, account_id: &str, addresses: &[AccountAddress]) {
    let emails = personal_emails_primary_first(addresses);
    let (core, id) = (core.clone(), account_id.to_owned());
    tokio::spawn(async move { sync(&core, &id, emails).await });
}

pub async fn sync(core: &Arc<Core>, account_id: &str, emails: Vec<String>) {
    let key = (account_id.to_owned(), signature(&emails));
    if key.1.is_empty() || !running().lock().expect("uid sync").insert(key.clone()) {
        return;
    }
    let guard = crate::account_keys::key_lock(account_id).await;
    let done =
        key_tag(core, account_id).map(|tag| (account_id.to_owned(), format!("{}|{tag}", key.1)));
    let fresh = done
        .as_ref()
        .is_some_and(|d| !published().lock().expect("uid sync").contains(d));
    if fresh
        && crate::keystore::confirm_own_key(core, account_id)
            .await
            .is_ok()
        && publish(core, account_id, &emails).await
    {
        published().lock().expect("uid sync").extend(done);
    }
    drop(guard);
    running().lock().expect("uid sync").remove(&key);
}

async fn publish(core: &Arc<Core>, account_id: &str, emails: &[String]) -> bool {
    let mut settled = sync_scope(core, account_id, EXTERNAL, emails).await;
    if matches!(
        core.keystore().get_pq_public_key(account_id),
        GetPublicKeyResponse::Ok { .. }
    ) {
        settled &= sync_scope(core, account_id, INTERNAL_PQ, emails).await;
    }
    settled
}

async fn rebuild(
    core: &Arc<Core>,
    account_id: &str,
    scope: &str,
    emails: &[String],
) -> Result<Option<Rebuilt>, String> {
    let history_events = keys::history(core.api(), account_id, scope)
        .await
        .map_err(|e| e.to_string())?;
    let args = ReformatKeyWithUidsArgs {
        account_id: account_id.to_owned(),
        scope: scope.to_owned(),
        emails: emails.to_vec(),
        history_events,
    };
    let c = core.clone();
    let reformatted =
        tokio::task::spawn_blocking(move || c.keystore().reformat_key_with_uids(args))
            .await
            .map_err(|e| e.to_string())?;
    let slot = (account_id.to_owned(), scope.to_owned());
    match reformatted {
        ReformatKeyWithUidsResponse::Rebuilt {
            public_key_armored,
            encrypted_private_key,
        } => Ok(Some(Rebuilt {
            public_key_armored,
            encrypted_private_key,
        })),
        ReformatKeyWithUidsResponse::Unchanged => {
            Ok(pending().lock().expect("uid sync").get(&slot).cloned())
        }
        ReformatKeyWithUidsResponse::Err(code) => Err(code.to_owned()),
    }
}

async fn upload(
    core: &Arc<Core>,
    account_id: &str,
    scope: &str,
    rebuilt: &Rebuilt,
) -> Result<(), ApiError> {
    keys::update(
        core.api(),
        account_id,
        scope,
        &rebuilt.public_key_armored,
        &rebuilt.encrypted_private_key,
    )
    .await
}

async fn sync_scope(core: &Arc<Core>, account_id: &str, scope: &str, emails: &[String]) -> bool {
    let slot = (account_id.to_owned(), scope.to_owned());
    for attempt in 0..2 {
        let rebuilt = match rebuild(core, account_id, scope, emails).await {
            Ok(Some(rebuilt)) => rebuilt,
            Ok(None) => return true,
            Err(err) => {
                tracing::warn!("uid sync: {scope} key not rebuilt: {err}");
                return false;
            }
        };
        if let Err(err) = crate::productkeys::require(core, account_id).await {
            tracing::warn!("uid sync: {scope} key not published: {err}");
            return false;
        }
        match upload(core, account_id, scope, &rebuilt).await {
            Ok(()) => {
                pending().lock().expect("uid sync").remove(&slot);
                let (c, id) = (core.clone(), account_id.to_owned());
                let _ = tokio::task::spawn_blocking(move || {
                    crate::keystore::save_key_history(&c, &id);
                    crate::keystore::rewrap_persisted(&c, &id);
                })
                .await;
                return true;
            }
            Err(err) if attempt == 0 && err.code() == Some(&ErrorCode::AccountKeyStale) => {
                pending().lock().expect("uid sync").remove(&slot);
                let _ = crate::send::dispatch::reload_account_keys(core, account_id).await;
            }
            Err(err) => {
                pending().lock().expect("uid sync").insert(slot, rebuilt);
                tracing::warn!("uid sync: {scope} key not published: {err}");
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests;
