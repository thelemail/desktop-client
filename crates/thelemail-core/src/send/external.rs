use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use thelemail_keystore::{EncryptToKeysArgs, EncryptToKeysResponse, MailScope};
use thelemail_mime::{
    MimeArgs, Party, RandomBoundaries, build_body_entity, build_mime, message_id_domain,
};

use super::error::{EncryptStage, SendError};
use super::internal::{
    ComposeInput, SendingAccount, mime_attachments, normalise_email, now_ms, release_date,
};
use super::keys::{KeyMaterial, build_envelope, sender_key};
use super::preview::{self, PreviewInput, build_preview};
use super::submission::{deliver_cleartext, intent_message};
use crate::Core;
use crate::api::send::{AttachmentDescriptor, SendEnvelope};
use crate::api::submission::{
    EncryptedCopy, RecipientParty, SubmitMessageRequest, SubmitMessageResponse, SubmitOutcome,
    submit,
};
use crate::api::{ApiError, ErrorCode, external_keys};
use crate::collections::rules::js_trim;
use crate::compose::signature::{SignatureImages, pack_body_for_send};
use crate::trust::RecipientBlock;
use crate::trust::enc::Approved;

const MAX_DISPLAY_NAME: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedRecipient {
    pub address: String,
    pub display: String,
    pub armored_key: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EncryptionGroup {
    pub addresses: Vec<String>,
    pub armored_keys: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalKeys {
    pub keyed: Vec<KeyedRecipient>,
    pub keyless: Vec<Party>,
}

#[derive(Debug, Clone, Default)]
pub struct ExternalSendOptions {
    pub approved: Option<HashMap<String, Approved>>,
    pub resolved: Option<ExternalKeys>,
    pub sent_message_id: Option<String>,
}

fn js_slice_utf16(s: &str, max: usize) -> String {
    let mut units = 0;
    let mut end = s.len();
    for (i, c) in s.char_indices() {
        if units + c.len_utf16() > max {
            end = i;
            break;
        }
        units += c.len_utf16();
    }
    s[..end].to_owned()
}

pub fn recipient_party(p: &Party) -> RecipientParty {
    let name = js_slice_utf16(js_trim(&p.display), MAX_DISPLAY_NAME);
    if name.is_empty() || name.to_lowercase() == normalise_email(&p.address) {
        return RecipientParty {
            name: None,
            address: p.address.clone(),
        };
    }
    RecipientParty {
        name: Some(name),
        address: p.address.clone(),
    }
}

fn recipient_parties(list: &[Party]) -> Option<Vec<RecipientParty>> {
    (!list.is_empty()).then(|| list.iter().map(recipient_party).collect())
}

pub fn encryption_groups(keyed: &[KeyedRecipient], visible: &[Party]) -> Vec<EncryptionGroup> {
    let disclosed: HashSet<String> = visible
        .iter()
        .map(|r| normalise_email(&r.address))
        .collect();
    let mut shared = EncryptionGroup::default();
    let mut blind: Vec<EncryptionGroup> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for k in keyed {
        let addr = normalise_email(&k.address);
        if !seen.insert(addr.clone()) {
            continue;
        }
        if disclosed.contains(&addr) {
            shared.addresses.push(k.address.clone());
            shared.armored_keys.push(k.armored_key.clone());
            continue;
        }
        blind.push(EncryptionGroup {
            addresses: vec![k.address.clone()],
            armored_keys: vec![k.armored_key.clone()],
        });
    }
    if shared.addresses.is_empty() {
        return blind;
    }
    let mut groups = vec![shared];
    groups.extend(blind);
    groups
}

pub async fn resolve_external_keys(
    core: &Arc<Core>,
    account_id: &str,
    recipients: &[Party],
    approved: Option<&HashMap<String, Approved>>,
) -> Result<ExternalKeys, SendError> {
    let mut out = ExternalKeys::default();
    let mut seen: HashSet<String> = HashSet::new();
    for r in recipients {
        let addr = normalise_email(&r.address);
        if !seen.insert(addr.clone()) {
            continue;
        }
        let no_key = |out: &mut ExternalKeys| {
            if let Some(approved) = approved
                && approved.get(&addr) != Some(&Approved::Cleartext)
            {
                return Err(SendError::EncryptionDowngrade {
                    address: r.address.clone(),
                });
            }
            out.keyless.push(r.clone());
            Ok(())
        };
        match external_keys::lookup(core.api(), account_id, &r.address).await {
            Ok(trust) if trust.status == "changed" => {
                return Err(SendError::ExternalKeyChange(Box::new(
                    RecipientBlock::external(&r.address, &trust),
                )));
            }
            Ok(trust) if trust.armored_key.is_empty() => no_key(&mut out)?,
            Ok(trust) => out.keyed.push(KeyedRecipient {
                address: r.address.clone(),
                display: r.display.clone(),
                armored_key: trust.armored_key,
                fingerprint: trust.fingerprint,
            }),
            Err(e) if e.code() == Some(&ErrorCode::ExternalKeyUnusable) => {
                return Err(SendError::EncryptionUnsupported {
                    address: r.address.clone(),
                });
            }
            Err(ApiError::NotFound(_)) => no_key(&mut out)?,
            Err(e) => return Err(SendError::from_api(&e)),
        }
    }
    Ok(out)
}

fn encrypt_groups(
    core: &Core,
    account_id: &str,
    groups: Vec<EncryptionGroup>,
    plaintext: &[u8],
) -> Result<Vec<EncryptedCopy>, SendError> {
    let mut copies = Vec::with_capacity(groups.len());
    for group in groups {
        match core.keystore().encrypt_to_keys(EncryptToKeysArgs {
            account_id: account_id.to_owned(),
            scope: MailScope::External,
            recipient_public_keys_armored: group.armored_keys,
            plaintext: plaintext.to_vec(),
            sign_with_vault_key: true,
            alias_id: None,
        }) {
            EncryptToKeysResponse::Ok { armored, .. } => copies.push(EncryptedCopy {
                encrypted_body: armored,
                addresses: group.addresses,
            }),
            EncryptToKeysResponse::Err {
                code: "external_profile_required",
                recipient_index,
                ..
            } => {
                let address = recipient_index
                    .and_then(|i| group.addresses.get(i))
                    .or_else(|| group.addresses.first())
                    .cloned()
                    .unwrap_or_default();
                return Err(SendError::EncryptionUnsupported { address });
            }
            EncryptToKeysResponse::Err { code: "locked", .. } => {
                return Err(SendError::Locked { alias: false });
            }
            EncryptToKeysResponse::Err { .. } => {
                return Err(SendError::Encrypt(EncryptStage::Keystore));
            }
        }
    }
    Ok(copies)
}

struct SentCopy {
    preview: Vec<u8>,
    mime: Vec<u8>,
    key: KeyMaterial,
    attachments: Option<Vec<AttachmentDescriptor>>,
}

pub async fn send_external(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &ExternalSendOptions,
) -> Result<SubmitMessageResponse, SendError> {
    let all: Vec<Party> = input
        .to
        .iter()
        .chain(&input.cc)
        .chain(&input.bcc)
        .cloned()
        .collect();
    if all.is_empty() {
        return Err(SendError::NoRecipients);
    }
    let account_id = account.account_id.as_str();
    let from_address = input
        .from_email
        .clone()
        .unwrap_or_else(|| account.email.clone());
    let from_name = input
        .from_name
        .clone()
        .or_else(|| account.full_name.clone())
        .unwrap_or_else(|| from_address.clone());
    let sender = match opts.sent_message_id {
        Some(_) => None,
        None => Some(sender_key(core, account_id, input.from_alias_id.as_deref()).await?),
    };

    let ExternalKeys { keyed, keyless } = match &opts.resolved {
        Some(resolved) => resolved.clone(),
        None => resolve_external_keys(core, account_id, &all, opts.approved.as_ref()).await?,
    };

    let current = now_ms();
    let now = release_date(input.scheduled_at.as_deref(), current)?;
    let mut images = SignatureImages::new(core, account_id);
    let packed = pack_body_for_send(input.body_html.as_deref(), current, &mut images).await;

    let mime_args = MimeArgs {
        from_name: from_name.clone(),
        from_address: from_address.clone(),
        to: input.to.clone(),
        cc: input.cc.clone(),
        bcc: Vec::new(),
        reply_to: input.reply_to.clone(),
        subject: input.subject.clone(),
        body: input.body.clone(),
        body_html: packed.body_html.clone(),
        date_ms: now,
        message_id: uuid::Uuid::new_v4().to_string(),
        message_id_domain: None,
        in_reply_to: input.in_reply_to_header.clone(),
        references: input.references.clone(),
        calendar: input.calendar.clone(),
        related_parts: packed.related_parts.clone(),
        attachments: mime_attachments(&input.attachments),
    };

    let groups = (!keyed.is_empty()).then(|| {
        let visible: Vec<Party> = input.to.iter().chain(&input.cc).cloned().collect();
        encryption_groups(&keyed, &visible)
    });
    let body_entity = groups
        .as_ref()
        .map(|_| build_body_entity(&mime_args, &mut RandomBoundaries));

    let sent_copy = match sender {
        None => None,
        Some(key) => {
            let attachments: Option<Vec<AttachmentDescriptor>> = input
                .attachments
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    a.sender_descriptor.as_ref().map(|d| AttachmentDescriptor {
                        ordinal: i as u32,
                        ..d.clone()
                    })
                })
                .collect();
            let preview_input = PreviewInput {
                from_name: &from_name,
                from_address: &from_address,
                to: &input.to,
                cc: &input.cc,
                bcc: &input.bcc,
                subject: &input.subject,
                body: &input.body,
                calendar_method: input.calendar.as_ref().map(|c| c.method.as_str()),
            };
            let mime = build_mime(
                &MimeArgs {
                    bcc: input.bcc.clone(),
                    message_id: uuid::Uuid::new_v4().to_string(),
                    message_id_domain: Some(message_id_domain(&from_address)),
                    attachments: Vec::new(),
                    ..mime_args.clone()
                },
                &mut RandomBoundaries,
            );
            Some(SentCopy {
                preview: preview::encode(&build_preview(&preview_input, true, now)),
                mime,
                key,
                attachments,
            })
        }
    };

    let worker = core.clone();
    let owner = account_id.to_owned();
    let (encrypted_copies, sent): (Option<Vec<EncryptedCopy>>, Option<SendEnvelope>) =
        tokio::task::spawn_blocking(move || {
            let copies = match (groups, body_entity) {
                (Some(groups), Some(entity)) => {
                    Some(encrypt_groups(&worker, &owner, groups, &entity)?)
                }
                _ => None,
            };
            let sent = match sent_copy {
                Some(c) => Some(build_envelope(
                    worker.keystore(),
                    &owner,
                    &c.preview,
                    &c.mime,
                    &c.key,
                    c.attachments
                        .ok_or(SendError::Encrypt(EncryptStage::AttachmentsUploading))?,
                )?),
                None => None,
            };
            Ok::<_, SendError>((copies, sent))
        })
        .await
        .map_err(|_| SendError::Encrypt(EncryptStage::Keystore))??;

    let request = SubmitMessageRequest {
        idempotency_key: uuid::Uuid::new_v4().to_string(),
        schema_version: 1,
        from: input.from_email.clone(),
        to: input.to.iter().map(recipient_party).collect(),
        cc: recipient_parties(&input.cc),
        bcc: recipient_parties(&input.bcc),
        subject: input.subject.clone(),
        reply_to: input.reply_to.as_ref().map(|p| p.address.clone()),
        in_reply_to_header: input.in_reply_to_header.clone(),
        references: (!input.references.is_empty()).then(|| input.references.clone()),
        sent,
        sent_message_id: opts.sent_message_id.clone(),
        encrypted_copies,
        scheduled_at: input.scheduled_at.clone(),
    };
    let outcome = submit(core.api(), account_id, &request)
        .await
        .map_err(|e| SendError::from_api(&e))?;
    let intent = match outcome {
        SubmitOutcome::Accepted(response) => return Ok(response),
        SubmitOutcome::Intent(intent) => intent,
    };
    if keyless.is_empty() {
        return Err(SendError::ServerError {
            scanner_retry_after_seconds: None,
            message: None,
        });
    }
    let message = intent_message(&intent, &mime_args, &mut RandomBoundaries);
    deliver_cleartext(core, account_id, &intent, &message).await
}
