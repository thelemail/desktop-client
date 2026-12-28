use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use thelemail_keystore::attframe::{self, AttHeader};
use thelemail_mime::Disposition;
use tokio::sync::SemaphorePermit;
use tokio_util::sync::CancellationToken;

use crate::Core;
use crate::api::attachments::{SlotGrant, SlotRequest, SlotRole, request_upload_slots};
use crate::api::send::AttachmentDescriptor;
use crate::api::{ApiError, PutError};
use crate::send::ComposeAttachment;
use crate::send::dispatch::reload_account_keys;
use crate::send::error::{EncryptStage, SendError};
use crate::send::keys::{KeyMaterial, encrypt_to, sender_key, sha256_b64};
use crate::send::resolve::{AcceptedKeys, resolve_recipient};

const TRANSIENT_STATUS: [u16; 5] = [401, 408, 409, 425, 429];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub filename: String,
    pub content_type: String,
    pub disposition: Disposition,
    pub content_id: Option<String>,
    pub bytes: Arc<Vec<u8>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copies {
    pub sender: Option<AttachmentDescriptor>,
    pub recipients: HashMap<String, AttachmentDescriptor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Transient,
    Refused,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Encrypting,
    Uploading,
    Progress(f32),
    Retrying,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ready(Copies),
    Failed(Failure),
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub auto_retries: u32,
    pub retry_delay: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            auto_retries: 1,
            retry_delay: Duration::from_millis(1500),
        }
    }
}

#[derive(Debug)]
enum Fault {
    Cancelled,
    Api(ApiError),
    Send(SendError),
}

impl From<PutError> for Fault {
    fn from(err: PutError) -> Self {
        match err {
            PutError::Cancelled => Self::Cancelled,
            PutError::Api(err) => Self::Api(err),
        }
    }
}

impl From<ApiError> for Fault {
    fn from(err: ApiError) -> Self {
        Self::Api(err)
    }
}

impl From<SendError> for Fault {
    fn from(err: SendError) -> Self {
        Self::Send(err)
    }
}

pub fn failure_of(err: &ApiError) -> Failure {
    match err.status() {
        Some(status) if (400..500).contains(&status) && !TRANSIENT_STATUS.contains(&status) => {
            Failure::Refused
        }
        _ => Failure::Transient,
    }
}

fn fault_failure(fault: &Fault) -> Failure {
    match fault {
        Fault::Api(err) => failure_of(err),
        Fault::Cancelled | Fault::Send(_) => Failure::Transient,
    }
}

fn disposition_name(d: Disposition) -> &'static str {
    match d {
        Disposition::Attachment => "attachment",
        Disposition::Inline => "inline",
    }
}

pub fn frame(source: &Source) -> Result<Vec<u8>, SendError> {
    attframe::build(
        &AttHeader {
            v: 1,
            filename: source.filename.clone(),
            content_type: if source.content_type.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                source.content_type.clone()
            },
            disposition: disposition_name(source.disposition).to_owned(),
            content_id: source.content_id.clone(),
            plaintext_size: 0,
            plaintext_sha256: Some(sha256_b64(&source.bytes)),
        },
        &source.bytes,
    )
    .map_err(|_| SendError::Encrypt(EncryptStage::Keystore))
}

#[derive(Debug, Clone)]
struct Recipient {
    account_id: String,
    key: KeyMaterial,
}

struct Sealed {
    key: KeyMaterial,
    account_id: Option<String>,
    cipher: Vec<u8>,
    sha: String,
}

async fn permit<'a>(
    core: &'a Core,
    cancel: &CancellationToken,
) -> Result<SemaphorePermit<'a>, Fault> {
    tokio::select! {
        _ = cancel.cancelled() => Err(Fault::Cancelled),
        permit = core.upload_permits().acquire() => permit.map_err(|_| Fault::Cancelled),
    }
}

async fn resolve_all(
    core: &Arc<Core>,
    account_id: &str,
    addresses: &[String],
    accepted: &AcceptedKeys,
    strict: bool,
) -> Result<Vec<Recipient>, SendError> {
    let mut out: Vec<Recipient> = Vec::new();
    for address in addresses {
        match resolve_recipient(core, account_id, address, accepted).await {
            Ok(r) => {
                if !out.iter().any(|o| o.account_id == r.account_id) {
                    out.push(Recipient {
                        account_id: r.account_id,
                        key: r.key,
                    });
                }
            }
            Err(SendError::RecipientUnknown { .. }) => {}
            Err(
                SendError::Tofu(_)
                | SendError::DirectoryVerificationFailed { .. }
                | SendError::NewestKeyUnconfirmed { .. }
                | SendError::ClockBehind,
            ) if !strict => {}
            Err(err) => return Err(err),
        }
    }
    Ok(out)
}

async fn seal(
    core: &Arc<Core>,
    account_id: &str,
    source: &Source,
    jobs: Vec<(KeyMaterial, Option<String>)>,
    cancel: &CancellationToken,
) -> Result<Vec<Sealed>, Fault> {
    let worker = core.clone();
    let owner = account_id.to_owned();
    let source = source.clone();
    let sealed = tokio::task::spawn_blocking(move || -> Result<Vec<Sealed>, SendError> {
        let framed = frame(&source)?;
        let mut out = Vec::with_capacity(jobs.len());
        for (key, account_id) in jobs {
            let cipher = encrypt_to(worker.keystore(), &owner, &framed, &key.public_key_armored)?;
            out.push(Sealed {
                sha: sha256_b64(&cipher),
                key,
                account_id,
                cipher,
            });
        }
        Ok(out)
    });
    let sealed = tokio::select! {
        _ = cancel.cancelled() => return Err(Fault::Cancelled),
        sealed = sealed => sealed.map_err(|_| SendError::Encrypt(EncryptStage::Keystore))??,
    };
    Ok(sealed)
}

fn slot_for(sealed: &Sealed, ordinal: u32) -> SlotRequest {
    SlotRequest {
        slot_id: uuid::Uuid::new_v4().to_string(),
        role: if sealed.account_id.is_some() {
            SlotRole::Recipient
        } else {
            SlotRole::Sender
        },
        recipient_account_id: sealed.account_id.clone(),
        ordinal,
        ciphertext_size_bytes: sealed.cipher.len() as u64,
        ciphertext_sha256: sealed.sha.clone(),
        key_fingerprint: sealed.key.fingerprint_b64.clone(),
    }
}

async fn put_all(
    core: &Arc<Core>,
    account_id: &str,
    sealed: &[Sealed],
    ordinal: u32,
    cancel: &CancellationToken,
    report: &(dyn Fn(Update) + Send + Sync),
) -> Result<Vec<AttachmentDescriptor>, Fault> {
    let slots: Vec<SlotRequest> = sealed.iter().map(|s| slot_for(s, ordinal)).collect();
    let grants: Vec<SlotGrant> = tokio::select! {
        _ = cancel.cancelled() => return Err(Fault::Cancelled),
        grants = request_upload_slots(core.api(), account_id, &slots) => grants?,
    };
    let total = sealed.len() as f32;
    let mut out = Vec::with_capacity(sealed.len());
    for (step, (s, slot)) in sealed.iter().zip(&slots).enumerate() {
        let grant = grants
            .iter()
            .find(|g| g.slot_id == slot.slot_id)
            .ok_or(Fault::Api(ApiError::Decode(
                "upload grant missing".to_owned(),
            )))?;
        let len = s.cipher.len().max(1) as f32;
        let progress = |sent: u64| {
            report(Update::Progress(
                ((step as f32 + sent as f32 / len) / total).min(1.0),
            ));
        };
        core.api()
            .put_blob(account_id, &grant.put_path, &s.cipher, &progress, cancel)
            .await?;
        out.push(AttachmentDescriptor {
            ordinal,
            object_key: grant.object_key.clone(),
            ciphertext_size_bytes: s.cipher.len() as u64,
            ciphertext_sha256: s.sha.clone(),
            key_fingerprint: s.key.fingerprint_b64.clone(),
        });
    }
    Ok(out)
}

async fn upload_once(
    core: &Arc<Core>,
    account_id: &str,
    source: &Source,
    addresses: &[String],
    ordinal: u32,
    cancel: &CancellationToken,
    report: &(dyn Fn(Update) + Send + Sync),
) -> Result<Copies, Fault> {
    let _permit = permit(core, cancel).await?;
    report(Update::Encrypting);
    let sender = sender_key(core, account_id, None).await?;
    let recipients = resolve_all(core, account_id, addresses, &AcceptedKeys::new(), false).await?;
    let mut jobs = vec![(sender, None)];
    jobs.extend(recipients.into_iter().map(|r| (r.key, Some(r.account_id))));
    let sealed = seal(core, account_id, source, jobs, cancel).await?;
    report(Update::Uploading);
    report(Update::Progress(0.0));
    let descriptors = put_all(core, account_id, &sealed, ordinal, cancel, report).await?;
    let mut copies = Copies::default();
    for (s, d) in sealed.iter().zip(descriptors) {
        match &s.account_id {
            None => copies.sender = Some(d),
            Some(id) => {
                copies.recipients.insert(id.clone(), d);
            }
        }
    }
    Ok(copies)
}

#[allow(clippy::too_many_arguments)]
pub async fn upload(
    core: &Arc<Core>,
    account_id: &str,
    source: &Source,
    addresses: &[String],
    ordinal: u32,
    policy: Policy,
    cancel: &CancellationToken,
    report: &(dyn Fn(Update) + Send + Sync),
) -> Outcome {
    let mut attempt = 0;
    let mut reloaded = false;
    loop {
        match upload_once(core, account_id, source, addresses, ordinal, cancel, report).await {
            Ok(copies) => return Outcome::Ready(copies),
            Err(Fault::Cancelled) => return Outcome::Cancelled,
            Err(fault) if !reloaded && stale(&fault) => {
                reloaded = true;
                if reload_account_keys(core, account_id).await.is_err() {
                    return Outcome::Failed(fault_failure(&fault));
                }
            }
            Err(fault) => {
                let failure = fault_failure(&fault);
                if cancel.is_cancelled() {
                    return Outcome::Cancelled;
                }
                if failure == Failure::Transient && attempt < policy.auto_retries {
                    report(Update::Retrying);
                    tokio::select! {
                        _ = cancel.cancelled() => return Outcome::Cancelled,
                        _ = tokio::time::sleep(policy.retry_delay) => {}
                    }
                    attempt += 1;
                    continue;
                }
                return Outcome::Failed(failure);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub source: Source,
    pub copies: Copies,
}

fn stale(fault: &Fault) -> bool {
    match fault {
        Fault::Send(err) => matches!(err, SendError::AccountKeyStale),
        Fault::Api(err) => matches!(SendError::from_api(err), SendError::AccountKeyStale),
        Fault::Cancelled => false,
    }
}

fn send_fault(fault: Fault) -> SendError {
    match fault {
        Fault::Send(err) => err,
        Fault::Api(err) => SendError::from_api(&err),
        Fault::Cancelled => SendError::Encrypt(EncryptStage::AttachmentsUploading),
    }
}

pub async fn ensure_recipient_copies(
    core: &Arc<Core>,
    account_id: &str,
    items: &mut [Uploaded],
    addresses: &[String],
    accepted: &AcceptedKeys,
    cancel: &CancellationToken,
) -> Result<(), SendError> {
    if items.is_empty() {
        return Ok(());
    }
    let sender = sender_key(core, account_id, None).await?;
    let recipients = resolve_all(core, account_id, addresses, accepted, true).await?;
    let silent = |_: Update| {};
    for (i, item) in items.iter_mut().enumerate() {
        let ordinal = i as u32;
        let mut jobs: Vec<(KeyMaterial, Option<String>)> = Vec::new();
        if item
            .copies
            .sender
            .as_ref()
            .is_none_or(|d| d.key_fingerprint != sender.fingerprint_b64)
        {
            jobs.push((sender.clone(), None));
        }
        for r in &recipients {
            let have = item
                .copies
                .recipients
                .get(&r.account_id)
                .is_some_and(|d| d.key_fingerprint == r.key.fingerprint_b64);
            if !have {
                jobs.push((r.key.clone(), Some(r.account_id.clone())));
            }
        }
        if jobs.is_empty() {
            continue;
        }
        let _permit = permit(core, cancel).await.map_err(send_fault)?;
        let sealed = seal(core, account_id, &item.source, jobs, cancel)
            .await
            .map_err(send_fault)?;
        let descriptors = put_all(core, account_id, &sealed, ordinal, cancel, &silent)
            .await
            .map_err(send_fault)?;
        for (s, d) in sealed.iter().zip(descriptors) {
            match &s.account_id {
                None => item.copies.sender = Some(d),
                Some(id) => {
                    item.copies.recipients.insert(id.clone(), d);
                }
            }
        }
    }
    Ok(())
}

pub fn compose_attachments(items: &[Uploaded]) -> Vec<ComposeAttachment> {
    items
        .iter()
        .map(|item| ComposeAttachment {
            filename: item.source.filename.clone(),
            content_type: item.source.content_type.clone(),
            disposition: item.source.disposition,
            content_id: item.source.content_id.clone(),
            bytes: item.source.bytes.clone(),
            sender_descriptor: item.copies.sender.clone(),
            recipient_descriptors: item.copies.recipients.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
