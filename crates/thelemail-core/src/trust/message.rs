use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use thelemail_store::list::MirrorMessage;
use thelemail_store::trust::{put_tier, sender_messages, untiered};

use super::official::official_facts;
use super::tiers::{
    AuthState, Channel, DelegatedSignerTrust, DirectoryTrust, ExternalKeyState, ExternalKeyStatus,
    MessageTrust, ServerSignature, ServerSignatureStatus, Signature, SignatureState, TrustFacts,
    derive,
};
use super::verify::SenderKeys;
use crate::api::ApiError;
use crate::api::external_keys::{self, ExternalKeyTrust};
use crate::directory::codes::{DirectoryCode, TlogOutcome};
use crate::directory::delegation::DelegationStop;
use crate::directory::official::{is_official_address, official_keys};
use crate::directory::roots::js_trim;
use crate::directory::verify::timestamp_millis;
use crate::directory::{self, Outcome, Sender};
use crate::{Core, CoreEvent, mirror};

const PENDING_BATCH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub trust: MessageTrust,
    pub facts: TrustFacts,
    pub settled: bool,
}

#[derive(Default)]
pub struct Lookups {
    senders: HashMap<String, Outcome<Sender>>,
    external: HashMap<String, Result<Option<ExternalKeyTrust>, ()>>,
    delegations: HashMap<(String, String), Result<Option<DelegatedSignerTrust>, ()>>,
}

impl Lookups {
    async fn sender(
        &mut self,
        core: &Arc<Core>,
        account_id: &str,
        address: &str,
    ) -> Outcome<Sender> {
        if let Some(hit) = self.senders.get(address) {
            return hit.clone();
        }
        let found = directory::sender(core, account_id, address, None).await;
        self.senders.insert(address.to_owned(), found.clone());
        found
    }

    async fn external(
        &mut self,
        core: &Arc<Core>,
        account_id: &str,
        address: &str,
    ) -> Result<Option<ExternalKeyTrust>, ()> {
        if let Some(hit) = self.external.get(address) {
            return hit.clone();
        }
        let found = match external_keys::lookup(core.api(), account_id, address).await {
            Ok(trust) => Ok(Some(trust)),
            Err(ApiError::NotFound(_)) => Ok(None),
            Err(_) => Err(()),
        };
        self.external.insert(address.to_owned(), found.clone());
        found
    }

    async fn delegation(
        &mut self,
        core: &Arc<Core>,
        account_id: &str,
        address: &str,
        delegation_id: &str,
    ) -> Result<Option<DelegatedSignerTrust>, ()> {
        let key = (address.to_owned(), delegation_id.to_owned());
        if let Some(hit) = self.delegations.get(&key) {
            return hit.clone();
        }
        let found =
            match directory::delegated_signer(core, account_id, address, delegation_id).await {
                Ok(signer) => Ok(signer.map(|s| DelegatedSignerTrust {
                    label: s.label,
                    address: s.address,
                    revoked_at: s.revoked_at,
                })),
                Err(DelegationStop::Refused(_)) => Ok(None),
                Err(DelegationStop::Unreachable(_)) => Err(()),
            };
        self.delegations.insert(key, found.clone());
        found
    }

    fn forget(&mut self, address: &str) {
        self.senders.remove(address);
        self.external.remove(address);
        self.delegations.retain(|(a, _), _| a != address);
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub(crate) fn b64_hex(value: &str) -> Option<String> {
    let bytes = STANDARD.decode(value).ok()?;
    (!bytes.is_empty()).then(|| bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn directory_trust(outcome: &Outcome<Sender>) -> Option<DirectoryTrust> {
    match outcome {
        Outcome::Verified(found) => {
            let v = &found.verification;
            Some(DirectoryTrust {
                ok: true,
                missing: false,
                statement: Some(v.statement.clone()),
                public_key_armored: Some(v.public_key_armored.clone()),
                first_contact: v.first_contact,
                same_workspace: false,
                verified_at_millis: Some(v.verified_at_millis),
                tlog: v.tlog.clone(),
                transition: v.transition.clone(),
                code: None,
                details: None,
            })
        }
        Outcome::Refused(refusal) => Some(DirectoryTrust {
            ok: false,
            missing: false,
            statement: None,
            public_key_armored: None,
            first_contact: false,
            same_workspace: false,
            verified_at_millis: None,
            tlog: refusal.tlog.clone().unwrap_or(TlogOutcome::NotConfigured),
            transition: None,
            code: Some(refusal.code),
            details: Some(refusal.details.clone()),
        }),
        Outcome::NotFound => Some(DirectoryTrust {
            ok: false,
            missing: true,
            statement: None,
            public_key_armored: None,
            first_contact: false,
            same_workspace: false,
            verified_at_millis: None,
            tlog: TlogOutcome::NotConfigured,
            transition: None,
            code: None,
            details: None,
        }),
        Outcome::Unreachable(_) => None,
    }
}

pub(crate) fn iso_seconds_millis(iso: &str) -> Option<i64> {
    iso.get(..19)
        .and_then(|s| timestamp_millis(&format!("{s}Z")))
}

fn external_state(trust: ExternalKeyTrust) -> Option<ExternalKeyState> {
    let status = match trust.status.as_str() {
        "pinned" => ExternalKeyStatus::Pinned,
        "changed" => ExternalKeyStatus::Changed,
        "unverified" => ExternalKeyStatus::Unverified,
        _ => return None,
    };
    let millis = iso_seconds_millis;
    Some(ExternalKeyState {
        status,
        fingerprint_hex: b64_hex(&trust.fingerprint),
        fingerprint_b64: (!trust.fingerprint.is_empty()).then(|| trust.fingerprint.clone()),
        previous_fingerprint_hex: trust.previous_fingerprint.as_deref().and_then(b64_hex),
        previous_first_seen_at_millis: trust.previous_first_seen_at.as_deref().and_then(millis),
        source: (!trust.source.is_empty()).then_some(trust.source),
        armored_key: (!trust.armored_key.is_empty()).then_some(trust.armored_key),
        first_seen_at_millis: millis(&trust.first_seen_at),
    })
}

fn signature(message: &MirrorMessage) -> Option<Signature> {
    message.signature_verdict.as_ref().map(|v| Signature {
        state: SignatureState::parse(&v.state),
        key_fingerprint_hex: v.key_fingerprint_hex.clone(),
        signed_at_millis: v.signed_at_millis,
        previous_key_retired_at_millis: v.previous_key_retired_at_millis,
    })
}

fn sender_keys(sender: &str, directory: &Outcome<Sender>) -> Option<SenderKeys> {
    if is_official_address(sender) {
        let keys = official_keys();
        return (!keys.is_empty()).then(|| SenderKeys::Official(keys.to_vec()));
    }
    match directory {
        Outcome::Verified(found) => Some(SenderKeys::directory(&found.verification)),
        _ => None,
    }
}

fn server_signature(message: &MirrorMessage, internal: bool, e2e: bool) -> Option<ServerSignature> {
    if internal
        || e2e
        || message
            .signer_delegation_id
            .as_deref()
            .is_some_and(|d| !d.is_empty())
    {
        return None;
    }
    let status = ServerSignatureStatus::parse(message.signature_status.as_deref()?)?;
    if status == ServerSignatureStatus::Encrypted {
        return None;
    }
    Some(ServerSignature {
        status,
        key_fingerprint_hex: message.signer_key_fingerprint.as_deref().and_then(b64_hex),
    })
}

pub async fn message(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
) -> Result<Option<Derived>, String> {
    let derived = derive_with(core, account_id, message_id, &mut Lookups::default()).await?;
    if let Some(d) = &derived
        && d.settled
    {
        core.emit(CoreEvent::TrustChanged {
            account_id: account_id.to_owned(),
            ids: vec![message_id.to_owned()],
        });
    }
    Ok(derived)
}

pub async fn derive_with(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    lookups: &mut Lookups,
) -> Result<Option<Derived>, String> {
    let Some(mut msg) = core.mirror().message(account_id, message_id)? else {
        return Ok(None);
    };
    if msg.direction == "sent" {
        return Ok(None);
    }
    let sender = js_trim(&msg.sender_address).to_lowercase();
    let internal = msg.source == "internal";
    let channel = Channel::parse(&msg.source).unwrap_or(Channel::InboundExternal);
    let e2e = internal || msg.encrypted;
    let mut settled = true;

    let found = if internal && !sender.is_empty() {
        lookups.sender(core, account_id, &sender).await
    } else {
        Outcome::NotFound
    };
    let directory = if internal && !sender.is_empty() {
        let trust = directory_trust(&found);
        settled &= trust.is_some();
        trust
    } else {
        None
    };

    if msg.signature_verdict.is_none()
        && super::verify::wants_keys(&msg.direction, &msg.source, &sender)
    {
        match sender_keys(&sender, &found) {
            Some(keys) => match mirror::fetch_body(core, account_id, message_id, Some(&keys)).await
            {
                Ok(()) => match core.mirror().message(account_id, message_id)? {
                    Some(fresh) => msg = fresh,
                    None => return Ok(None),
                },
                Err(err) => {
                    tracing::warn!("trust: verifying {message_id} failed: {err}");
                    settled = false;
                }
            },
            None => settled &= !matches!(found, Outcome::Unreachable(_)),
        }
    }

    let external_key = if !internal && e2e && !sender.is_empty() {
        match lookups.external(core, account_id, &sender).await {
            Ok(found) => found.and_then(external_state),
            Err(()) => {
                settled = false;
                None
            }
        }
    } else {
        None
    };

    let delegation = msg.signer_delegation_id.clone().filter(|d| !d.is_empty());
    let delegated_signer = match delegation {
        Some(id) if msg.signature_status.as_deref() == Some("verified") && !sender.is_empty() => {
            match lookups.delegation(core, account_id, &sender, &id).await {
                Ok(found) => found,
                Err(()) => {
                    settled = false;
                    None
                }
            }
        }
        _ => None,
    };

    let signature = signature(&msg);
    let facts = TrustFacts {
        channel,
        sender_address: msg.sender_address.clone(),
        e2e,
        official: Some(official_facts(
            &msg.sender_address,
            channel,
            signature.as_ref(),
            msg.mime.as_deref(),
        )),
        signature,
        directory,
        external_key,
        domain_auth: Some(msg.auth.clone()),
        domain_auth_state: AuthState::from_dmarc(msg.auth.dmarc.as_deref()),
        delegated_signer,
        server_signature: server_signature(&msg, internal, e2e),
        attested_sender: msg.attested_sender_address.clone(),
        now_millis: now_millis(),
    };
    let trust = derive(&facts);
    if settled {
        let tier = trust.tier.as_str();
        core.mirror().with_conn(account_id, |conn| {
            put_tier(conn, message_id, Some(tier), facts.now_millis).map_err(|e| e.to_string())
        })?;
    }
    Ok(Some(Derived {
        trust,
        facts,
        settled,
    }))
}

pub async fn derive_pending(core: &Arc<Core>, account_id: &str) -> Result<usize, String> {
    let ids = core.mirror().with_conn(account_id, |conn| {
        untiered(conn, PENDING_BATCH).map_err(|e| e.to_string())
    })?;
    rederive(core, account_id, &ids, &mut Lookups::default()).await
}

async fn rederive(
    core: &Arc<Core>,
    account_id: &str,
    ids: &[String],
    lookups: &mut Lookups,
) -> Result<usize, String> {
    let mut changed = Vec::new();
    for id in ids {
        match derive_with(core, account_id, id, lookups).await {
            Ok(Some(d)) if d.settled => changed.push(id.clone()),
            Ok(_) => {}
            Err(err) => tracing::warn!("trust: deriving {id} failed: {err}"),
        }
    }
    let count = changed.len();
    if count > 0 {
        core.emit(CoreEvent::TrustChanged {
            account_id: account_id.to_owned(),
            ids: changed,
        });
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcceptStop {
    NothingToAccept,
    Refused(DirectoryCode),
    Unreachable,
}

pub async fn accept_key_change(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<usize, AcceptStop> {
    let address = js_trim(address).to_lowercase();
    if address.is_empty() {
        return Err(AcceptStop::NothingToAccept);
    }
    let mut lookups = Lookups::default();
    match lookups.external(core, account_id, &address).await {
        Ok(Some(trust)) if trust.status == "changed" && !trust.fingerprint.is_empty() => {
            external_keys::accept(core.api(), account_id, &address, &trust.fingerprint)
                .await
                .map_err(|_| AcceptStop::Unreachable)?;
        }
        Ok(_) | Err(()) => accept_directory_key(core, account_id, &address).await?,
    }
    lookups.forget(&address);
    let ids = core
        .mirror()
        .with_conn(account_id, |conn| {
            sender_messages(conn, &address).map_err(|e| e.to_string())
        })
        .map_err(|_| AcceptStop::Unreachable)?;
    rederive(core, account_id, &ids, &mut lookups)
        .await
        .map_err(|_| AcceptStop::Unreachable)
}

pub async fn sender_key_changed(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<usize, String> {
    let address = js_trim(address).to_lowercase();
    let ids = core.mirror().with_conn(account_id, |conn| {
        sender_messages(conn, &address).map_err(|e| e.to_string())
    })?;
    rederive(core, account_id, &ids, &mut Lookups::default()).await
}

async fn accept_directory_key(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<(), AcceptStop> {
    let fingerprint = match directory::sender(core, account_id, address, None).await {
        Outcome::Refused(r) if r.code == DirectoryCode::FingerprintChanged => r
            .details
            .current_fingerprint
            .filter(|f| !f.is_empty())
            .ok_or(AcceptStop::NothingToAccept)?,
        Outcome::Refused(r) => return Err(AcceptStop::Refused(r.code)),
        Outcome::Unreachable(_) => return Err(AcceptStop::Unreachable),
        Outcome::Verified(_) | Outcome::NotFound => return Err(AcceptStop::NothingToAccept),
    };
    match directory::sender(core, account_id, address, Some(&fingerprint)).await {
        Outcome::Verified(_) => Ok(()),
        Outcome::Refused(r) => Err(AcceptStop::Refused(r.code)),
        Outcome::Unreachable(_) => Err(AcceptStop::Unreachable),
        Outcome::NotFound => Err(AcceptStop::NothingToAccept),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::codes::{Details, Refusal};

    #[test]
    fn server_fingerprints_arrive_as_base64() {
        assert_eq!(
            b64_hex("pwV4+KcFePinBXj4pwV4+KcFePg=").as_deref(),
            Some("a70578f8a70578f8a70578f8a70578f8a70578f8")
        );
        assert_eq!(b64_hex(""), None);
        assert_eq!(b64_hex("not base64!"), None);
    }

    #[test]
    fn a_refusal_carries_its_code_and_log_finding_into_the_facts() {
        let mut refusal = Refusal::new(
            DirectoryCode::FingerprintChanged,
            Details {
                current_version: Some(4),
                previous_version: Some(3),
                ..Details::default()
            },
        );
        refusal.tlog = Some(TlogOutcome::NotConfigured);
        let trust = directory_trust(&Outcome::Refused(Box::new(refusal))).expect("trust");
        assert!(!trust.ok && !trust.missing);
        assert_eq!(trust.code, Some(DirectoryCode::FingerprintChanged));
        assert_eq!(trust.details.and_then(|d| d.current_version), Some(4));

        let missing = directory_trust(&Outcome::NotFound).expect("missing");
        assert!(missing.missing && !missing.ok);
        assert_eq!(
            directory_trust(&Outcome::Unreachable(directory::Unreachable::Store)),
            None
        );
    }

    #[test]
    fn external_keys_map_to_the_web_shape() {
        let state = external_state(ExternalKeyTrust {
            address: "ana@proton.me".into(),
            fingerprint: "pwV4+KcFePinBXj4pwV4+KcFePg=".into(),
            algorithm: "x".into(),
            armored_key: String::new(),
            source: "wkd".into(),
            status: "changed".into(),
            first_seen_at: "2026-01-05T00:00:00Z".into(),
            previous_fingerprint: Some("q83N".into()),
            previous_first_seen_at: None,
        })
        .expect("state");
        assert_eq!(state.status, ExternalKeyStatus::Changed);
        assert_eq!(state.previous_fingerprint_hex.as_deref(), Some("abcdcd"));
        assert_eq!(state.first_seen_at_millis, Some(1_767_571_200_000));
        assert_eq!(state.armored_key, None);
        assert!(
            external_state(ExternalKeyTrust {
                status: "other".into(),
                ..ExternalKeyTrust::default()
            })
            .is_none()
        );
    }
}
