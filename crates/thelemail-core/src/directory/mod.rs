pub mod codes;
pub mod delegation;
pub mod official;
pub mod retired;
pub mod roots;
pub mod tlog;
pub mod verify;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use serde::Serialize;
use thelemail_store::directory::{Pins, seen};

use crate::Core;
use crate::api::ApiError;
use crate::api::directory::{AccountLookup, lookup};
use codes::{Refusal, TlogCheck};
use delegation::{DelegationStop, Signed};
use roots::{Root, directory_root, js_trim};
use verify::{
    OwnKey, OwnStatement, PreviousKey, Served, Statement, Verification, check_statement, settle,
    settle_own, transition_from, verified_previous_key,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreachable {
    Locked,
    Api(ApiError),
    Store,
    Verifier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Refused(Box<Refusal>),
    Unreachable(Unreachable),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome<T> {
    Verified(T),
    Refused(Box<Refusal>),
    NotFound,
    Unreachable(Unreachable),
}

impl<T> From<Stop> for Outcome<T> {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Refused(r) => Self::Refused(r),
            Stop::Unreachable(u) => Self::Unreachable(u),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedReadDelegate {
    pub id: String,
    pub public_key_armored: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub verification: Verification,
    pub full_name: String,
    pub shared: bool,
    pub read_delegates: Vec<VerifiedReadDelegate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub verification: Verification,
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousSenderKey {
    pub fingerprint: String,
    pub public_key_armored: String,
    pub retired_at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedSigner {
    pub label: String,
    pub address: String,
    pub revoked_at: Option<String>,
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn unlocked(core: &Core, account_id: &str) -> bool {
    core.keystore()
        .status()
        .accounts
        .iter()
        .any(|a| a.account_id == account_id && a.unlocked)
}

fn root() -> Result<&'static Root, Stop> {
    directory_root().ok_or(Stop::Unreachable(Unreachable::Verifier))
}

fn ready(core: &Core, account_id: &str) -> Result<&'static Root, Stop> {
    if !unlocked(core, account_id) {
        return Err(Stop::Unreachable(Unreachable::Locked));
    }
    root()
}

fn pinned_fingerprint(core: &Core, account_id: &str, address: &str) -> Option<String> {
    let address = js_trim(address).to_lowercase();
    core.mirror()
        .with_conn(account_id, |conn| {
            seen(conn, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
        .map(|s| s.key_fingerprint.to_lowercase())
}

async fn fetch(
    core: &Core,
    account_id: &str,
    address: &str,
    previous: Option<&str>,
) -> Result<AccountLookup, Outcome<()>> {
    match lookup(core.api(), account_id, address, None, previous).await {
        Ok(found) => Ok(found),
        Err(ApiError::NotFound(_)) => Err(Outcome::NotFound),
        Err(err) => Err(Outcome::Unreachable(Unreachable::Api(err))),
    }
}

fn previous_of(found: &AccountLookup) -> Option<PreviousKey> {
    found.previous_key.as_ref().map(|p| PreviousKey {
        fingerprint: p.fingerprint.clone(),
        public_key_armored: p.public_key_armored.clone(),
    })
}

fn verify_lookup(
    core: &Core,
    account_id: &str,
    found: &AccountLookup,
    requested: &str,
    accept: Option<&str>,
    root: &Root,
) -> Result<Verification, Stop> {
    let previous = previous_of(found);
    let served = Served {
        public_key_armored: &found.public_key_armored,
        statement_raw: found.directory_statement_raw.as_deref(),
        signature: &found.directory_signature,
        previous_key: previous.as_ref(),
    };
    let stmt = check_statement(&served, requested, root)?;
    let tlog = TlogCheck::not_configured();
    core.mirror()
        .with_conn(account_id, |conn| {
            Ok(settle(
                conn,
                &served,
                stmt,
                requested,
                &tlog,
                accept,
                now_millis(),
            ))
        })
        .map_err(|_| Stop::Unreachable(Unreachable::Store))?
}

fn retype<T>(o: Outcome<()>) -> Outcome<T> {
    match o {
        Outcome::Verified(()) => Outcome::Unreachable(Unreachable::Verifier),
        Outcome::Refused(r) => Outcome::Refused(r),
        Outcome::NotFound => Outcome::NotFound,
        Outcome::Unreachable(u) => Outcome::Unreachable(u),
    }
}

async fn resolve(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    accept: Option<String>,
    previous: Option<String>,
) -> Result<(AccountLookup, Verification), Outcome<()>> {
    let root = ready(core, account_id).map_err(Outcome::from)?;
    let previous = previous.or_else(|| pinned_fingerprint(core, account_id, address));
    let found = fetch(core, account_id, address, previous.as_deref()).await?;
    let (c, id, addr) = (core.clone(), account_id.to_owned(), address.to_owned());
    tokio::task::spawn_blocking(move || -> Result<_, Stop> {
        let verified = verify_lookup(&c, &id, &found, &addr, accept.as_deref(), root)?;
        Ok((found, verified))
    })
    .await
    .map_err(|_| Outcome::Unreachable(Unreachable::Verifier))?
    .map_err(Outcome::from)
}

fn read_delegates(
    found: &AccountLookup,
    address: &str,
    now_millis: i64,
    root: &Root,
) -> Vec<VerifiedReadDelegate> {
    found
        .read_delegates
        .iter()
        .filter(|d| {
            let signed = Signed {
                id: &d.id,
                public_key_armored: &d.public_key_armored,
                statement: Some(&d.statement),
                statement_signature: Some(&d.statement_signature),
            };
            match delegation::verify_read_delegate(signed, address, now_millis, root) {
                Ok(_) => true,
                Err(stop) => {
                    tracing::warn!(id = %d.id, ?stop, "read delegate did not verify");
                    false
                }
            }
        })
        .map(|d| VerifiedReadDelegate {
            id: d.id.clone(),
            public_key_armored: d.public_key_armored.clone(),
        })
        .collect()
}

pub async fn recipient(
    core: &Arc<Core>,
    account_id: &str,
    normalised: &str,
    accept: Option<&str>,
) -> Outcome<Recipient> {
    let (found, verification) = match resolve(
        core,
        account_id,
        normalised,
        accept.map(str::to_owned),
        None,
    )
    .await
    {
        Ok(v) => v,
        Err(o) => return retype(o),
    };
    let Ok(root) = root() else {
        return Outcome::Unreachable(Unreachable::Verifier);
    };
    let server_now = now_millis().saturating_add(core.net().clock_offset_ms());
    let now = now_millis().max(server_now);
    let address = normalised.to_owned();
    let delegates = {
        let found = found.clone();
        tokio::task::spawn_blocking(move || read_delegates(&found, &address, now, root)).await
    };
    let Ok(read_delegates) = delegates else {
        return Outcome::Unreachable(Unreachable::Verifier);
    };
    Outcome::Verified(Recipient {
        verification,
        full_name: found.full_name,
        shared: found.shared == Some(true),
        read_delegates,
    })
}

pub async fn sender(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    accept: Option<&str>,
) -> Outcome<Sender> {
    let address = js_trim(address).to_lowercase();
    if address.is_empty() {
        return Outcome::NotFound;
    }
    match resolve(core, account_id, &address, accept.map(str::to_owned), None).await {
        Ok((found, verification)) => Outcome::Verified(Sender {
            verification,
            workspace_id: found.workspace_id,
        }),
        Err(o) => retype(o),
    }
}

pub async fn previous_key(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    current: &Statement,
    fingerprint: &str,
) -> Outcome<Option<PreviousSenderKey>> {
    let address = js_trim(address).to_lowercase();
    let fingerprint = fingerprint.to_lowercase();
    if address.is_empty()
        || fingerprint.is_empty()
        || transition_from(current, &fingerprint).is_none()
    {
        return Outcome::Verified(None);
    }
    let (found, verification) =
        match resolve(core, account_id, &address, None, Some(fingerprint.clone())).await {
            Ok(v) => v,
            Err(o) => return retype(o),
        };
    let previous = previous_of(&found);
    let fp = fingerprint.clone();
    let found = tokio::task::spawn_blocking(move || {
        verified_previous_key(&verification.statement, previous.as_ref(), &fp)
    })
    .await;
    match found {
        Ok(found) => Outcome::Verified(found.map(|(armored, t)| PreviousSenderKey {
            fingerprint,
            public_key_armored: armored,
            retired_at_millis: t.retired_at_millis,
        })),
        Err(_) => Outcome::Unreachable(Unreachable::Verifier),
    }
}

pub async fn own(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    key_fingerprint: &str,
) -> Outcome<OwnStatement> {
    let root = match ready(core, account_id) {
        Ok(root) => root,
        Err(stop) => return stop.into(),
    };
    let found = match fetch(core, account_id, address, None).await {
        Ok(found) => found,
        Err(o) => return retype(o),
    };
    let (c, id, addr, fp) = (
        core.clone(),
        account_id.to_owned(),
        address.to_owned(),
        key_fingerprint.to_owned(),
    );
    let settled = tokio::task::spawn_blocking(move || -> Result<OwnStatement, Stop> {
        let served = Served {
            public_key_armored: &found.public_key_armored,
            statement_raw: found.directory_statement_raw.as_deref(),
            signature: &found.directory_signature,
            previous_key: None,
        };
        let stmt = check_statement(&served, &addr, root)?;
        let tlog = TlogCheck::not_configured();
        let expected = OwnKey {
            account_id: &id,
            key_fingerprint: &fp,
        };
        c.mirror()
            .with_conn(&id, |conn| {
                Ok(settle_own(conn, stmt, expected, &tlog, now_millis()))
            })
            .map_err(|_| Stop::Unreachable(Unreachable::Store))?
    })
    .await;
    match settled {
        Ok(Ok(own)) => Outcome::Verified(own),
        Ok(Err(stop)) => stop.into(),
        Err(_) => Outcome::Unreachable(Unreachable::Verifier),
    }
}

pub async fn delegated_signer(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    delegation_id: &str,
) -> Result<Option<DelegatedSigner>, DelegationStop> {
    let address = js_trim(address).to_lowercase();
    if address.is_empty() || delegation_id.is_empty() {
        return Ok(None);
    }
    if !unlocked(core, account_id) {
        return Err(DelegationStop::Unreachable(Unreachable::Locked));
    }
    let root = directory_root().ok_or(DelegationStop::Unreachable(Unreachable::Verifier))?;
    let found = match lookup(core.api(), account_id, &address, None, None).await {
        Ok(found) => found,
        Err(err) => return Err(DelegationStop::Unreachable(Unreachable::Api(err))),
    };
    let Some(matched) = found
        .delegations
        .into_iter()
        .find(|d| d.id == delegation_id)
    else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let signed = Signed {
            id: &matched.id,
            public_key_armored: &matched.public_key_armored,
            statement: matched.statement.as_deref(),
            statement_signature: matched.statement_signature.as_deref(),
        };
        delegation::verify_delegation(signed, &address, root).map(|statement| {
            Some(DelegatedSigner {
                label: matched.label.clone(),
                address: statement.address,
                revoked_at: statement.revoked_at,
            })
        })
    })
    .await
    .map_err(|_| DelegationStop::Unreachable(Unreachable::Verifier))?
}
