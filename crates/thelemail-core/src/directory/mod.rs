pub mod codes;
pub mod delegation;
pub mod official;
pub mod retired;
pub mod roots;
pub mod tlog;
pub mod verify;

#[cfg(test)]
pub(crate) mod tests;

use std::sync::Arc;

use serde::Serialize;
use thelemail_store::directory::{Pins, seen};
use thelemail_store::tlog::state as tlog_state;

use crate::Core;
use crate::api::ApiError;
use crate::api::directory::{AccountLookup, ConsistencyProof, Previous, lookup};
use codes::{Details, DirectoryCode, PENDING_TLOG_CODES, Refusal, TlogCheck};
use delegation::{DelegationStop, Signed};
use roots::{Root, directory_root, js_trim};
use thelemail_store::directory::{IdentityMark, SeenRecord};
use verify::{
    Checked, IdentityCheck, OwnKey, OwnStatement, PreviousKey, Served, Statement, Verification,
    check_statement, settle, settle_own, strict_base64, transition_from, verified_previous_key,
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

fn pinned(core: &Core, account_id: &str, address: &str) -> Option<SeenRecord> {
    let address = js_trim(address).to_lowercase();
    core.mirror()
        .with_conn(account_id, |conn| {
            seen(conn, Pins::Contacts, &address).map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
}

pub(crate) fn has_pin(core: &Core, account_id: &str, address: &str) -> bool {
    pinned(core, account_id, address).is_some()
}

fn accepted_tree_size(core: &Core, account_id: &str) -> Option<u64> {
    let policy = tlog::policy()?;
    core.mirror()
        .with_conn(account_id, |conn| {
            tlog_state(conn, &policy.origin).map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
        .map(|s| s.tree_size)
}

async fn fetch(
    core: &Core,
    account_id: &str,
    address: &str,
    previous: Previous<'_>,
) -> Result<AccountLookup, Outcome<()>> {
    let since = accepted_tree_size(core, account_id);
    match lookup(core.api(), account_id, address, since, previous).await {
        Ok(found) => Ok(found),
        Err(ApiError::NotFound(_)) => Err(Outcome::NotFound),
        Err(err) => Err(Outcome::Unreachable(Unreachable::Api(err))),
    }
}

struct PreviousKeys {
    external: Option<PreviousKey>,
    pq: Option<PreviousKey>,
}

fn previous_key_of(p: &crate::api::directory::PreviousKey) -> PreviousKey {
    PreviousKey {
        fingerprint: p.fingerprint.clone(),
        public_key_armored: p.public_key_armored.clone(),
    }
}

fn previous_of(found: &AccountLookup) -> PreviousKeys {
    PreviousKeys {
        external: found.previous_key.as_ref().map(previous_key_of),
        pq: found
            .pq_key
            .as_ref()
            .and_then(|k| k.previous_key.as_ref())
            .map(previous_key_of),
    }
}

fn served<'a>(found: &'a AccountLookup, previous: &'a PreviousKeys) -> Served<'a> {
    let pq = found
        .pq_key
        .as_ref()
        .filter(|k| !k.public_key_armored.is_empty());
    Served {
        public_key_armored: &found.public_key_armored,
        statement_raw: found.directory_statement_raw.as_deref(),
        signature: &found.directory_signature,
        previous_key: previous.external.as_ref(),
        transition_pages: &found.key_transition_pages,
        pq_public_key_armored: pq.map(|k| k.public_key_armored.as_str()),
        pq_previous_key: previous.pq.as_ref(),
        pq_transition_pages: pq.map_or(&[], |k| k.key_transition_pages.as_slice()),
    }
}

#[derive(Clone, Copy)]
enum Logged {
    Directory,
    MailIdentity,
}

impl Logged {
    fn consistency(self, found: AccountLookup) -> Option<ConsistencyProof> {
        match self {
            Self::Directory => found.tlog_consistency,
            Self::MailIdentity => found
                .mail_identity
                .and_then(|id| id.get("statementTlogConsistency").cloned())
                .and_then(|c| serde_json::from_value(c).ok()),
        }
    }
}

async fn check_log(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    input: tlog::Owned,
    logged: Logged,
) -> Result<TlogCheck, Stop> {
    tlog::check(core, account_id, input, |since| async move {
        lookup(
            core.api(),
            account_id,
            address,
            Some(since),
            Previous::default(),
        )
        .await
        .map(|found| logged.consistency(found))
    })
    .await
    .map_err(Stop::Unreachable)
}

async fn check_lookup_log(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    found: &AccountLookup,
) -> Result<TlogCheck, Stop> {
    let statement = found
        .directory_statement_raw
        .as_deref()
        .and_then(strict_base64)
        .unwrap_or_default();
    let input = tlog::Owned {
        label: address.to_lowercase(),
        statement,
        proof: found.tlog_proof.clone(),
        consistency: found.tlog_consistency.clone(),
    };
    check_log(core, account_id, address, input, Logged::Directory).await
}

fn identity_refused(code: DirectoryCode, address: &str) -> Stop {
    Stop::Refused(Box::new(Refusal::new(
        code,
        Details {
            requested_address: Some(address.to_owned()),
            ..Details::default()
        },
    )))
}

async fn check_identity(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    found: &AccountLookup,
    stmt: &Statement,
    root: &'static Root,
) -> Result<IdentityCheck, Stop> {
    let Some(mut identity) = found.mail_identity.clone() else {
        return Ok(IdentityCheck::Absent);
    };
    let Some(fields) = identity.as_object_mut() else {
        return Err(identity_refused(
            DirectoryCode::MailIdentityInvalid,
            address,
        ));
    };
    fields.insert(
        "accountId".to_owned(),
        serde_json::Value::String(stmt.account_id.clone()),
    );
    let field = |name: &str| fields.get(name).and_then(|v| v.as_str()).map(str::to_owned);
    let statement = field("statement").as_deref().and_then(strict_base64);
    let proof = field("statementTlogProof");
    let consistency = fields
        .get("statementTlogConsistency")
        .cloned()
        .and_then(|c| serde_json::from_value(c).ok());
    let public_key = found.public_key_armored.clone();
    let verdict = tokio::task::spawn_blocking(move || {
        thelemail_trust::verify::mail_identity(&identity, &public_key, &root.armored)
    })
    .await
    .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?
    .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?;
    let checked = match verdict {
        thelemail_trust::verify::Verdict::Accepted(id) => id,
        thelemail_trust::verify::Verdict::Refused(failure) => {
            return Err(identity_refused(
                DirectoryCode::from_identity(&failure.code),
                address,
            ));
        }
    };
    let Some(statement) = statement else {
        return Err(identity_refused(
            DirectoryCode::MailIdentityInvalid,
            address,
        ));
    };
    let input = tlog::Owned {
        label: checked.label,
        statement,
        proof,
        consistency,
    };
    let tlog = check_log(core, account_id, address, input, Logged::MailIdentity).await?;
    if tlog
        .failed_code()
        .is_some_and(|c| PENDING_TLOG_CODES.contains(&c))
    {
        return Ok(IdentityCheck::Pending);
    }
    if let Some(enforced) = tlog.enforced {
        return Err(Stop::Refused(Box::new(enforced)));
    }
    Ok(IdentityCheck::Verified(IdentityMark {
        epoch: checked.authority_epoch,
        revision: checked.delegation_revision,
    }))
}

async fn checked_statement(
    found: &AccountLookup,
    requested: &str,
    root: &'static Root,
) -> Result<Statement, Stop> {
    let (found, requested) = (found.clone(), requested.to_owned());
    tokio::task::spawn_blocking(move || {
        let previous = previous_of(&found);
        check_statement(&served(&found, &previous), &requested, root)
    })
    .await
    .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?
}

fn verify_lookup(
    core: &Core,
    account_id: &str,
    found: &AccountLookup,
    stmt: Statement,
    requested: &str,
    checked: &Checked<'_>,
) -> Result<Verification, Stop> {
    let previous = previous_of(found);
    let served = served(found, &previous);
    core.mirror()
        .with_conn(account_id, |conn| {
            Ok(settle(
                conn,
                &served,
                stmt,
                requested,
                checked,
                now_millis(),
            ))
        })
        .map_err(|_| Stop::Unreachable(Unreachable::Store))?
}

async fn previous_keys_behind_pin(
    core: &Core,
    account_id: &str,
    address: &str,
    pin: &SeenRecord,
    stmt: &verify::Statement,
    found: &mut AccountLookup,
) {
    let pinned = pin.key_fingerprint.to_lowercase();
    let pinned_pq = pin.pq_key_fingerprint.as_ref().map(|p| p.to_lowercase());
    let served_pq = stmt
        .pq_key
        .as_ref()
        .map(|k| k.key_fingerprint.to_lowercase());
    let key = (pinned != stmt.key_fingerprint && found.previous_key.is_none()).then_some(pinned);
    let pq_key = pinned_pq.filter(|p| {
        served_pq.as_ref().is_some_and(|s| s != p)
            && found
                .pq_key
                .as_ref()
                .is_some_and(|k| k.previous_key.is_none())
    });
    if key.is_none() && pq_key.is_none() {
        return;
    }
    let asked = Previous {
        key: key.as_deref(),
        pq_key: pq_key.as_deref(),
    };
    let Ok(again) = fetch(core, account_id, address, asked).await else {
        return;
    };
    if again.directory_statement_raw != found.directory_statement_raw {
        return;
    }
    if key.is_some() {
        found.previous_key = again.previous_key;
    }
    if let (Some(pq), Some(fresh)) = (found.pq_key.as_mut(), again.pq_key)
        && pq_key.is_some()
    {
        pq.previous_key = fresh.previous_key;
    }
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
    let asked = Previous {
        key: previous.as_deref(),
        pq_key: None,
    };
    let mut found = fetch(core, account_id, address, asked).await?;
    let stmt = checked_statement(&found, address, root)
        .await
        .map_err(Outcome::from)?;
    if previous.is_none()
        && let Some(pin) = pinned(core, account_id, address)
    {
        previous_keys_behind_pin(core, account_id, address, &pin, &stmt, &mut found).await;
    }
    let tlog = check_lookup_log(core, account_id, address, &found)
        .await
        .map_err(Outcome::from)?;
    let identity = check_identity(core, account_id, address, &found, &stmt, root)
        .await
        .map_err(Outcome::from)?;
    let (c, id, addr) = (core.clone(), account_id.to_owned(), address.to_owned());
    let shared = found.shared == Some(true);
    tokio::task::spawn_blocking(move || -> Result<_, Stop> {
        let checked = Checked {
            tlog: &tlog,
            identity,
            accept: accept.as_deref(),
        };
        let verified =
            verify_lookup(&c, &id, &found, stmt, &addr, &checked).map_err(|stop| match stop {
                Stop::Refused(mut refusal) => {
                    refusal.shared = shared;
                    Stop::Refused(refusal)
                }
                other => other,
            })?;
        Ok((found, verified))
    })
    .await
    .map_err(|_| Outcome::Unreachable(Unreachable::Verifier))?
    .map_err(Outcome::from)
}

fn signed_read_delegates(
    found: &AccountLookup,
    address: &str,
    now_millis: i64,
    root: &Root,
) -> Vec<(VerifiedReadDelegate, Vec<u8>, Option<String>)> {
    found
        .read_delegates
        .iter()
        .filter_map(|d| {
            let signed = Signed {
                id: &d.id,
                public_key_armored: &d.public_key_armored,
                statement: Some(&d.statement),
                statement_signature: Some(&d.statement_signature),
            };
            match delegation::verify_read_delegate(signed, address, now_millis, root) {
                Ok(accepted) => Some((
                    VerifiedReadDelegate {
                        id: d.id.clone(),
                        public_key_armored: d.public_key_armored.clone(),
                    },
                    accepted.canonical,
                    d.tlog_proof.clone(),
                )),
                Err(stop) => {
                    tracing::warn!(id = %d.id, ?stop, "read delegate did not verify");
                    None
                }
            }
        })
        .collect()
}

async fn read_delegates(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    signed: Vec<(VerifiedReadDelegate, Vec<u8>, Option<String>)>,
) -> Vec<VerifiedReadDelegate> {
    let address = js_trim(address).to_lowercase();
    let mut out = Vec::with_capacity(signed.len());
    for (delegate, canonical, proof) in signed {
        let input = tlog::Owned {
            label: address.clone(),
            statement: canonical,
            proof,
            consistency: None,
        };
        match check_log(core, account_id, &address, input, Logged::Directory).await {
            Ok(check) if check.enforced.is_none() => out.push(delegate),
            Ok(check) => {
                tracing::warn!(id = %delegate.id, code = ?check.failed_code(), "read delegate is not in the log");
            }
            Err(stop) => {
                tracing::warn!(id = %delegate.id, ?stop, "read delegate log check unreachable");
            }
        }
    }
    out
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
    let signed = {
        let found = found.clone();
        tokio::task::spawn_blocking(move || signed_read_delegates(&found, &address, now, root))
            .await
    };
    let Ok(signed) = signed else {
        return Outcome::Unreachable(Unreachable::Verifier);
    };
    let read_delegates = read_delegates(core, account_id, normalised, signed).await;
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
        verified_previous_key(&verification.statement, previous.external.as_ref(), &fp)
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
    pq_key_fingerprint: Option<&str>,
) -> Outcome<OwnStatement> {
    let root = match ready(core, account_id) {
        Ok(root) => root,
        Err(stop) => return stop.into(),
    };
    let found = match fetch(core, account_id, address, Previous::default()).await {
        Ok(found) => found,
        Err(o) => return retype(o),
    };
    let own_found = AccountLookup {
        previous_key: None,
        ..found.clone()
    };
    let stmt = match checked_statement(&own_found, address, root).await {
        Ok(stmt) => stmt,
        Err(stop) => return stop.into(),
    };
    let tlog = match check_lookup_log(core, account_id, address, &found).await {
        Ok(tlog) => tlog,
        Err(stop) => return stop.into(),
    };
    let (c, id, fp, pq) = (
        core.clone(),
        account_id.to_owned(),
        key_fingerprint.to_owned(),
        pq_key_fingerprint.map(str::to_owned),
    );
    let settled = tokio::task::spawn_blocking(move || -> Result<OwnStatement, Stop> {
        let expected = OwnKey {
            account_id: &id,
            key_fingerprint: &fp,
            pq_key_fingerprint: pq.as_deref(),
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
    let found = match lookup(core.api(), account_id, &address, None, Previous::default()).await {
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
