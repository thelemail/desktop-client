use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use thelemail_keystore::{
    CreateSigningDelegationKeyArgs, CreateSigningDelegationKeyResponse, DelegateKey,
    GenerateForwardingKeyArgs, GenerateForwardingKeyResponse, GetPublicKeyResponse,
    SignDetachedArgs, SignDetachedResponse,
};

use super::Addresses;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::delegations::{self, NewSigningDelegation, SigningDelegation};
use crate::api::read_delegations::{
    self, ForwardDelivery, ForwardingMode, ForwardingState, NewReadDelegation, ReadDelegation,
    RotateReadDelegation,
};
use crate::compose::identities::AccountAddress;
use crate::keystore::OwnKeyBlock;
use crate::{Core, CoreEvent};

pub const AUTHORIZATION_TYPE: &str = "thelemail-read-delegation/v1";

pub const VALIDITY_DAYS: [u32; 3] = [90, 365, 730];

pub const PQ_KEY_ALGORITHM: &str = "openpgp-mldsa65-mlkem768-v6";

fn cell(account_id: &str, address_id: &str) -> String {
    format!("{account_id}\u{0}{address_id}")
}

impl Addresses {
    pub fn signing(&self, account_id: &str, address_id: &str) -> Option<Vec<SigningDelegation>> {
        self.signing.data(&cell(account_id, address_id))
    }

    pub fn signing_failed(&self, account_id: &str, address_id: &str) -> bool {
        self.signing
            .get(&cell(account_id, address_id))
            .error()
            .is_some()
    }

    pub fn forwarding(&self, account_id: &str, address_id: &str) -> Option<Vec<ReadDelegation>> {
        self.forwarding.data(&cell(account_id, address_id))
    }

    pub fn forwarding_failed(&self, account_id: &str, address_id: &str) -> bool {
        self.forwarding
            .get(&cell(account_id, address_id))
            .error()
            .is_some()
    }

    pub(super) fn forget_delegates(&self, account_id: &str) {
        let prefix = cell(account_id, "");
        self.signing.forget_where(|k| k.starts_with(&prefix));
        self.forwarding.forget_where(|k| k.starts_with(&prefix));
    }

    pub(super) fn forget_all_delegates(&self) {
        self.signing.forget_all();
        self.forwarding.forget_all();
    }
}

fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::AddressesChanged {
        account_id: account_id.to_owned(),
    });
}

pub fn delegable(account_id: &str, address: &AccountAddress) -> bool {
    address
        .custom_domain_id
        .as_deref()
        .is_some_and(|d| !d.is_empty())
        && !address.shared
        && address.account_id == account_id
}

pub fn forwardable(account_id: &str, manage: bool, address: &AccountAddress) -> bool {
    address
        .custom_domain_id
        .as_deref()
        .is_some_and(|d| !d.is_empty())
        && (address.account_id == account_id || (address.shared && manage))
}

pub async fn load_signing(core: &Arc<Core>, account_id: &str, address_id: &str) {
    let loaded = core
        .addresses()
        .signing
        .load(&cell(account_id, address_id), || {
            delegations::list(core.api(), account_id, address_id)
        })
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        changed(core, account_id);
    }
}

pub async fn load_forwarding(core: &Arc<Core>, account_id: &str, address_id: &str) {
    let loaded = core
        .addresses()
        .forwarding
        .load(&cell(account_id, address_id), || {
            read_delegations::list(core.api(), account_id, address_id)
        })
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        changed(core, account_id);
    }
}

pub async fn load_all(
    core: &Arc<Core>,
    account_id: &str,
    manage: bool,
    addresses: &[AccountAddress],
) {
    let signing = addresses
        .iter()
        .filter(|a| delegable(account_id, a))
        .map(|a| load_signing(core, account_id, &a.id));
    let forwarding = addresses
        .iter()
        .filter(|a| forwardable(account_id, manage, a))
        .map(|a| load_forwarding(core, account_id, &a.id));
    futures_util::future::join(
        futures_util::future::join_all(signing),
        futures_util::future::join_all(forwarding),
    )
    .await;
}

pub async fn load_for_view(core: &Arc<Core>, account_id: &str) {
    let Some(view) = super::manage::current_view(core, account_id) else {
        return;
    };
    load_all(core, account_id, view.manage, &view.source).await;
}

fn put_signing(core: &Core, account_id: &str, address_id: &str, next: SigningDelegation) {
    let key = cell(account_id, address_id);
    let updated = core.addresses().signing.update(&key, |list| {
        match list.iter_mut().find(|d| d.id == next.id) {
            Some(slot) => *slot = next.clone(),
            None => list.insert(0, next.clone()),
        }
    });
    if !updated {
        core.addresses().signing.seed(&key, vec![next]);
    }
    changed(core, account_id);
}

fn put_forwarding(core: &Core, account_id: &str, address_id: &str, next: ReadDelegation) {
    let key = cell(account_id, address_id);
    let updated = core.addresses().forwarding.update(&key, |list| {
        match list.iter_mut().find(|d| d.id == next.id) {
            Some(slot) => *slot = next.clone(),
            None => list.insert(0, next.clone()),
        }
    });
    if !updated {
        core.addresses().forwarding.seed(&key, vec![next]);
    }
    changed(core, account_id);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationStatus {
    Active,
    Expired,
    Revoked,
}

impl DelegationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            DelegationStatus::Active => "active",
            DelegationStatus::Expired => "expired",
            DelegationStatus::Revoked => "revoked",
        }
    }
}

fn millis(at: &str) -> Option<i64> {
    at.parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

pub fn delegation_status(
    revoked_at: Option<&str>,
    not_after: &str,
    now_ms: i64,
) -> DelegationStatus {
    if revoked_at.is_some_and(|r| !r.is_empty()) {
        return DelegationStatus::Revoked;
    }
    match millis(not_after) {
        Some(end) if end <= now_ms => DelegationStatus::Expired,
        Some(_) => DelegationStatus::Active,
        None => DelegationStatus::Active,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryTone {
    Ok,
    Warn,
    Neutral,
}

impl DeliveryTone {
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryTone::Ok => "ok",
            DeliveryTone::Warn => "warn",
            DeliveryTone::Neutral => "neutral",
        }
    }
}

pub fn delivery_tone(status: &str) -> DeliveryTone {
    match status {
        "delivered" => DeliveryTone::Ok,
        "pending" | "sending" | "queued" => DeliveryTone::Neutral,
        _ => DeliveryTone::Warn,
    }
}

pub fn delivery_label(status: &str) -> String {
    use thelemail_i18n::m;
    match status {
        "pending" | "sending" | "queued" => m::settings_forwarding_status_sending(),
        "delivered" => m::settings_forwarding_status_delivered(),
        "failed" => m::settings_forwarding_status_failed(),
        "not_forwarded_encrypted" => m::settings_forwarding_status_encrypted(),
        "not_forwarded_missing_copy" => m::settings_forwarding_status_missing_copy(),
        "not_forwarded_needs_key" => m::settings_forwarding_status_needs_key(),
        "not_forwarded_spam" => m::settings_forwarding_status_spam(),
        "loop_suppressed" => m::settings_forwarding_status_loop(),
        other => return other.to_owned(),
    }
    .to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeliverySummary {
    pub delivered: u64,
    pub skipped: u64,
    pub failed: u64,
    pub latest: Option<ForwardDelivery>,
}

pub fn summarise(d: &ReadDelegation) -> DeliverySummary {
    let mut out = DeliverySummary {
        latest: d.recent.first().cloned(),
        ..DeliverySummary::default()
    };
    for r in &d.recent {
        match r.status.as_str() {
            "delivered" => out.delivered += 1,
            "failed" => out.failed += 1,
            status if delivery_tone(status) == DeliveryTone::Warn => out.skipped += 1,
            _ => {}
        }
    }
    out
}

pub fn classical_copy(post_quantum: bool, d: &ReadDelegation) -> bool {
    post_quantum
        && d.mode != ForwardingMode::Plain
        && d.state != ForwardingState::Revoked
        && d.key_algorithm.as_deref() != Some(PQ_KEY_ALGORITHM)
}

pub fn signer_summary(items: &[SigningDelegation]) -> String {
    let active = items.iter().filter(|d| d.revoked_at.is_none()).count();
    if active == 0 {
        return String::new();
    }
    thelemail_i18n::m::settings_address_signers_summary(active as u64)
}

pub fn forward_summary(items: &[ReadDelegation]) -> String {
    let live: Vec<&str> = items
        .iter()
        .filter(|f| matches!(f.state, ForwardingState::Active | ForwardingState::Paused))
        .map(|f| f.label.as_str())
        .collect();
    if live.is_empty() {
        return String::new();
    }
    thelemail_i18n::m::settings_address_forwards_to(live.join(", "))
}

pub fn pending_summary(items: &[ReadDelegation]) -> String {
    let pending = items
        .iter()
        .filter(|f| f.state == ForwardingState::PendingVerification)
        .count();
    if pending == 0 {
        return String::new();
    }
    thelemail_i18n::m::settings_address_pending_summary(pending as u64)
}

pub fn authorization_timestamp(millis: i64) -> String {
    let seconds = millis.div_euclid(1000);
    jiff::Timestamp::from_second(seconds)
        .map(|t| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default()
}

pub struct Authorization<'a> {
    pub account_id: &'a str,
    pub address: &'a str,
    pub destination: &'a str,
    pub encryption_key_fingerprint: &'a str,
    pub issued_at: &'a str,
    pub signer_key_fingerprint: &'a str,
    pub mode: ForwardingMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Canonical<'a> {
    account_id: &'a str,
    address: String,
    destination: String,
    encryption_key_fingerprint: String,
    issued_at: &'a str,
    permissions: [&'static str; 1],
    signer_key_fingerprint: String,
    #[serde(rename = "type")]
    kind: &'static str,
}

pub fn permission(mode: ForwardingMode) -> &'static str {
    match mode {
        ForwardingMode::Encrypted => "decrypt-forwarded",
        ForwardingMode::Plain => "forward-plaintext",
    }
}

pub fn canonical_authorization(a: &Authorization<'_>) -> Vec<u8> {
    serde_json::to_vec(&Canonical {
        account_id: a.account_id,
        address: a.address.trim().to_lowercase(),
        destination: a.destination.trim().to_lowercase(),
        encryption_key_fingerprint: a.encryption_key_fingerprint.to_lowercase(),
        issued_at: a.issued_at,
        permissions: [permission(a.mode)],
        signer_key_fingerprint: a.signer_key_fingerprint.to_lowercase(),
        kind: AUTHORIZATION_TYPE,
    })
    .expect("authorization encodes")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegateError {
    Locked,
    Unconfirmed(OwnKeyBlock),
    Paused,
    Key,
    Sign,
    Api(ApiError),
}

impl From<ApiError> for DelegateError {
    fn from(err: ApiError) -> Self {
        DelegateError::Api(err)
    }
}

pub struct CreatedSigning {
    pub delegation: SigningDelegation,
    pub key: DelegateKey,
}

pub async fn create_signing(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    email: &str,
    label: &str,
    valid_for_days: u32,
) -> Result<CreatedSigning, DelegateError> {
    crate::policy::allow_key_change(core)
        .await
        .map_err(|_| DelegateError::Paused)?;
    let generated = crate::keystore::create_signing_delegation_key(
        core,
        CreateSigningDelegationKeyArgs {
            account_id: account_id.to_owned(),
            email: email.trim().to_lowercase(),
            valid_for_days,
        },
    )
    .await
    .map_err(|_| DelegateError::Key)?;
    let (key, revoked) = match generated {
        CreateSigningDelegationKeyResponse::Ok {
            key,
            revoked_public_key_armored,
            ..
        } => (key, revoked_public_key_armored),
        CreateSigningDelegationKeyResponse::Err("locked") => return Err(DelegateError::Locked),
        CreateSigningDelegationKeyResponse::Err(_) => return Err(DelegateError::Key),
    };
    let delegation = delegations::create(
        core.api(),
        account_id,
        address_id,
        &NewSigningDelegation {
            label: label.trim().to_owned(),
            public_key_armored: key.public_key_armored.clone(),
            revoked_public_key_armored: revoked,
        },
    )
    .await?;
    put_signing(core, account_id, address_id, delegation.clone());
    Ok(CreatedSigning { delegation, key })
}

pub async fn revoke_signing(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    delegation_id: &str,
) -> Result<SigningDelegation, ApiError> {
    let revoked = delegations::revoke(core.api(), account_id, address_id, delegation_id).await?;
    put_signing(core, account_id, address_id, revoked.clone());
    Ok(revoked)
}

struct Prepared {
    key: Option<DelegateKey>,
    authorization: String,
    authorization_signature: String,
}

async fn prepare(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
    destination: &str,
    mode: ForwardingMode,
) -> Result<Prepared, DelegateError> {
    crate::policy::allow_key_change(core)
        .await
        .map_err(|_| DelegateError::Paused)?;
    crate::keystore::confirm_own_key(core, account_id)
        .await
        .map_err(DelegateError::Unconfirmed)?;
    let GetPublicKeyResponse::Ok { fingerprint, .. } = core.keystore().get_public_key(account_id)
    else {
        return Err(DelegateError::Locked);
    };
    let own = hex::encode(fingerprint);
    let key = match mode {
        ForwardingMode::Plain => None,
        ForwardingMode::Encrypted => match crate::keystore::generate_forwarding_key(
            core,
            GenerateForwardingKeyArgs {
                account_id: account_id.to_owned(),
                email: address.trim().to_lowercase(),
            },
        )
        .await
        .map_err(|_| DelegateError::Key)?
        {
            GenerateForwardingKeyResponse::Ok(key) => Some(key),
            GenerateForwardingKeyResponse::Err("locked") => return Err(DelegateError::Locked),
            GenerateForwardingKeyResponse::Err(_) => return Err(DelegateError::Key),
        },
    };
    let now = jiff::Timestamp::now()
        .as_millisecond()
        .saturating_add(core.net().clock_offset_ms());
    let issued_at = authorization_timestamp(now);
    let data = canonical_authorization(&Authorization {
        account_id,
        address,
        destination,
        encryption_key_fingerprint: key.as_ref().map_or("", |k| k.key_fingerprint_hex.as_str()),
        issued_at: &issued_at,
        signer_key_fingerprint: &own,
        mode,
    });
    let signed = {
        let core = core.clone();
        let args = SignDetachedArgs {
            account_id: account_id.to_owned(),
            data: data.clone(),
        };
        tokio::task::spawn_blocking(move || core.keystore().sign_detached(args))
            .await
            .map_err(|_| DelegateError::Sign)?
    };
    let signature = match signed {
        SignDetachedResponse::Ok {
            signature,
            key_fingerprint_hex,
            ..
        } if key_fingerprint_hex.eq_ignore_ascii_case(&own) => signature,
        SignDetachedResponse::Err { code: "locked", .. } => return Err(DelegateError::Locked),
        _ => return Err(DelegateError::Sign),
    };
    Ok(Prepared {
        key,
        authorization: STANDARD.encode(&data),
        authorization_signature: STANDARD.encode(&signature),
    })
}

pub struct ForwardingSetup<'a> {
    pub address: &'a str,
    pub label: &'a str,
    pub destination: &'a str,
    pub mode: ForwardingMode,
}

pub async fn create_forwarding(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    setup: ForwardingSetup<'_>,
) -> Result<Option<DelegateKey>, DelegateError> {
    let destination = setup.destination.trim().to_lowercase();
    let prepared = prepare(core, account_id, setup.address, &destination, setup.mode).await?;
    let created = read_delegations::create(
        core.api(),
        account_id,
        address_id,
        &NewReadDelegation {
            label: setup.label.trim().to_owned(),
            mode: setup.mode,
            public_key_armored: prepared.key.as_ref().map(|k| k.public_key_armored.clone()),
            destination,
            authorization: prepared.authorization,
            authorization_signature: prepared.authorization_signature,
        },
    )
    .await?;
    put_forwarding(core, account_id, address_id, created);
    Ok(prepared.key)
}

pub async fn rotate_forwarding(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    address: &str,
    current: &ReadDelegation,
) -> Result<Option<DelegateKey>, DelegateError> {
    let prepared = prepare(
        core,
        account_id,
        address,
        &current.destination,
        current.mode,
    )
    .await?;
    read_delegations::rotate(
        core.api(),
        account_id,
        address_id,
        &current.id,
        &RotateReadDelegation {
            public_key_armored: prepared
                .key
                .as_ref()
                .map(|k| k.public_key_armored.clone())
                .unwrap_or_default(),
            authorization: prepared.authorization,
            authorization_signature: prepared.authorization_signature,
        },
    )
    .await?;
    load_forwarding(core, account_id, address_id).await;
    Ok(prepared.key)
}

pub async fn pause_forwarding(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<(), ApiError> {
    let next = read_delegations::pause(core.api(), account_id, address_id, id).await?;
    put_forwarding(core, account_id, address_id, next);
    Ok(())
}

pub async fn resume_forwarding(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<(), ApiError> {
    let next = read_delegations::resume(core.api(), account_id, address_id, id).await?;
    put_forwarding(core, account_id, address_id, next);
    Ok(())
}

pub async fn revoke_forwarding(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<ReadDelegation, ApiError> {
    let revoked = read_delegations::revoke(core.api(), account_id, address_id, id).await?;
    put_forwarding(core, account_id, address_id, revoked.clone());
    Ok(revoked)
}

pub async fn resend_confirmation(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<(), ApiError> {
    read_delegations::resend_confirmation(core.api(), account_id, address_id, id).await
}

#[cfg(test)]
mod tests;
