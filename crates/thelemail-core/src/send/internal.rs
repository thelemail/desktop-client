use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use thelemail_keystore::{EncryptToKeysArgs, EncryptToKeysResponse, MailScope};
use thelemail_mime::{
    CalendarPart, Disposition, MimeArgs, MimeAttachment, Party, RandomBoundaries, build_mime,
    message_id_domain,
};

use super::error::{EncryptStage, Refusal, SendError};
use super::keys::{KeyMaterial, build_envelope, sender_key};
use super::preview::{self, PreviewInput, build_preview};
use super::resolve::{AcceptedKeys, ResolvedRecipient, resolve_recipient};
use crate::Core;
use crate::api::send::{
    self, AttachmentDescriptor, ForwardCopy, InternalSendRequest, InternalSendResponse,
    SendRecipient,
};
use crate::collections::rules::js_trim;
use crate::compose::signature::{SignatureImages, pack_body_for_send};
use crate::recipient::canonical;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeAttachment {
    pub filename: String,
    pub content_type: String,
    pub disposition: Disposition,
    pub content_id: Option<String>,
    pub bytes: Arc<Vec<u8>>,
    pub sender_descriptor: Option<AttachmentDescriptor>,
    pub recipient_descriptors: HashMap<String, AttachmentDescriptor>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposeInput {
    pub to: Vec<Party>,
    pub cc: Vec<Party>,
    pub bcc: Vec<Party>,
    pub reply_to: Option<Party>,
    pub subject: String,
    pub body: String,
    pub body_html: Option<String>,
    pub in_reply_to_message_id: Option<String>,
    pub in_reply_to_header: Option<String>,
    pub references: Vec<String>,
    pub calendar: Option<CalendarPart>,
    pub attachments: Vec<ComposeAttachment>,
    pub from_email: Option<String>,
    pub from_name: Option<String>,
    pub from_alias_id: Option<String>,
    pub scheduled_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendingAccount {
    pub account_id: String,
    pub email: String,
    pub full_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct InternalSendOptions {
    pub accepted_keys: AcceptedKeys,
    pub deliver_only: Option<HashSet<String>>,
}

pub(crate) fn normalise_email(s: &str) -> String {
    js_trim(s).to_lowercase()
}

pub fn release_date(scheduled_at: Option<&str>, now_ms: i64) -> Result<i64, SendError> {
    let Some(at) = scheduled_at.filter(|s| !s.is_empty()) else {
        return Ok(now_ms);
    };
    at.parse::<jiff::Timestamp>()
        .map(|t| t.as_millisecond())
        .map_err(|_| SendError::Rejected {
            refusal: Some(Refusal::BadSendTime),
            message: None,
        })
}

pub(crate) fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub(crate) fn mime_attachments(attachments: &[ComposeAttachment]) -> Vec<MimeAttachment> {
    attachments
        .iter()
        .map(|a| MimeAttachment {
            filename: a.filename.clone(),
            content_type: if a.content_type.is_empty() {
                "application/octet-stream".to_owned()
            } else {
                a.content_type.clone()
            },
            bytes: a.bytes.to_vec(),
            disposition: a.disposition,
            content_id: a.content_id.clone(),
        })
        .collect()
}

struct Target {
    account_id: String,
    key: KeyMaterial,
    address: String,
}

pub async fn send_internal(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &InternalSendOptions,
) -> Result<InternalSendResponse, SendError> {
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

    let sender = sender_key(core, account_id, input.from_alias_id.as_deref()).await?;

    let deliverable: Vec<&Party> = input
        .to
        .iter()
        .chain(&input.cc)
        .chain(&input.bcc)
        .filter(|p| {
            opts.deliver_only
                .as_ref()
                .is_none_or(|only| only.contains(&normalise_email(&p.address)))
        })
        .collect();
    if deliverable.is_empty() {
        return Err(SendError::NoRecipients);
    }

    let mut resolutions: Vec<(String, ResolvedRecipient)> = Vec::new();
    let mut delivered_to: HashMap<String, String> = HashMap::new();
    for p in deliverable {
        let addr = canonical(&p.address);
        let resolved = match resolutions.iter().find(|(a, _)| *a == addr) {
            Some((_, r)) => r.clone(),
            None => {
                let r =
                    resolve_recipient(core, account_id, &p.address, &opts.accepted_keys).await?;
                resolutions.push((addr.clone(), r.clone()));
                r
            }
        };
        let typed = normalise_email(&p.address);
        if typed != addr && !delivered_to.contains_key(&resolved.account_id) {
            delivered_to.insert(resolved.account_id.clone(), typed);
        }
    }
    let mut targets: Vec<Target> = Vec::new();
    for (addr, r) in &resolutions {
        if !targets.iter().any(|t| t.account_id == r.account_id) {
            targets.push(Target {
                account_id: r.account_id.clone(),
                key: r.key.clone(),
                address: addr.clone(),
            });
        }
    }

    let enrich = |p: &Party| -> Party {
        let addr = canonical(&p.address);
        match resolutions.iter().find(|(a, _)| *a == addr) {
            Some((_, r)) if !r.full_name.is_empty() => Party::new(r.full_name.clone(), &p.address),
            _ => p.clone(),
        }
    };
    let to: Vec<Party> = input.to.iter().map(enrich).collect();
    let cc: Vec<Party> = input.cc.iter().map(enrich).collect();
    let bcc: Vec<Party> = input.bcc.iter().map(enrich).collect();

    let current = now_ms();
    let now = release_date(input.scheduled_at.as_deref(), current)?;
    let message_uuid = uuid::Uuid::new_v4().to_string();
    let domain = message_id_domain(&from_address);
    let external_message_id = format!("<{message_uuid}@{domain}>");
    let mut images = SignatureImages::new(core, account_id);
    let packed = pack_body_for_send(input.body_html.as_deref(), current, &mut images).await;

    let mime_args = MimeArgs {
        from_name: from_name.clone(),
        from_address: from_address.clone(),
        to: to.clone(),
        cc: cc.clone(),
        bcc: bcc.clone(),
        reply_to: input.reply_to.clone(),
        subject: input.subject.clone(),
        body: input.body.clone(),
        body_html: packed.body_html,
        date_ms: now,
        message_id: message_uuid,
        message_id_domain: Some(domain),
        in_reply_to: input.in_reply_to_header.clone(),
        references: input.references.clone(),
        calendar: input.calendar.clone(),
        related_parts: packed.related_parts,
        attachments: Vec::new(),
    };
    let preview_input = PreviewInput {
        from_name: &from_name,
        from_address: &from_address,
        to: &to,
        cc: &cc,
        bcc: &bcc,
        subject: &input.subject,
        body: &input.body,
        calendar_method: input.calendar.as_ref().map(|c| c.method.as_str()),
    };
    let sender_mime = build_mime(&mime_args, &mut RandomBoundaries);
    let sender_preview = preview::encode(&build_preview(&preview_input, true, now));
    let has_bcc = !bcc.is_empty();
    let without_bcc = MimeArgs {
        bcc: Vec::new(),
        ..mime_args.clone()
    };
    let recipient_mime = if has_bcc {
        build_mime(&without_bcc, &mut RandomBoundaries)
    } else {
        sender_mime.clone()
    };
    let recipient_base = build_preview(&preview_input, false, now);
    let preview_for = |id: &str| -> Vec<u8> {
        match delivered_to.get(id) {
            Some(tagged) => preview::encode(&preview::MessagePreview {
                delivered_to: Some(tagged.clone()),
                ..recipient_base.clone()
            }),
            None if has_bcc => preview::encode(&recipient_base),
            None => sender_preview.clone(),
        }
    };

    let mut sender_atts: Vec<AttachmentDescriptor> = Vec::new();
    let mut atts_by_account: HashMap<String, Vec<AttachmentDescriptor>> = HashMap::new();
    if !input.attachments.is_empty() {
        for (i, a) in input.attachments.iter().enumerate() {
            let d = a
                .sender_descriptor
                .as_ref()
                .ok_or(SendError::Encrypt(EncryptStage::AttachmentsUploading))?;
            sender_atts.push(AttachmentDescriptor {
                ordinal: i as u32,
                ..d.clone()
            });
        }
        for t in &targets {
            let mut list = Vec::new();
            for (i, a) in input.attachments.iter().enumerate() {
                let rec = a
                    .recipient_descriptors
                    .get(&t.account_id)
                    .filter(|r| r.key_fingerprint == t.key.fingerprint_b64)
                    .ok_or(SendError::Encrypt(
                        EncryptStage::AttachmentsUploadingRecipient,
                    ))?;
                list.push(AttachmentDescriptor {
                    ordinal: i as u32,
                    ..rec.clone()
                });
            }
            atts_by_account.insert(t.account_id.clone(), list);
        }
    }

    let jobs: Vec<(Vec<u8>, KeyMaterial, Vec<AttachmentDescriptor>)> = targets
        .iter()
        .map(|t| {
            (
                preview_for(&t.account_id),
                t.key.clone(),
                atts_by_account.remove(&t.account_id).unwrap_or_default(),
            )
        })
        .collect();
    let forward_targets: Vec<(String, String, String)> = {
        let mut seen: Vec<(String, String, String)> = Vec::new();
        for (_, r) in &resolutions {
            for d in &r.read_delegates {
                if !seen.iter().any(|(id, _, _)| *id == d.id) {
                    seen.push((
                        d.id.clone(),
                        r.account_id.clone(),
                        d.public_key_armored.clone(),
                    ));
                }
            }
        }
        seen
    };
    let forward_plain = (!forward_targets.is_empty()).then(|| {
        build_mime(
            &MimeArgs {
                attachments: mime_attachments(&input.attachments),
                ..without_bcc
            },
            &mut RandomBoundaries,
        )
    });

    let worker = core.clone();
    let owner = account_id.to_owned();
    let alias_id = input.from_alias_id.clone();
    let sealed = tokio::task::spawn_blocking(move || {
        let ks = worker.keystore();
        let sent = build_envelope(
            ks,
            &owner,
            &sender_preview,
            &sender_mime,
            &sender,
            sender_atts,
        )?;
        let mut envelopes = Vec::with_capacity(jobs.len());
        for (preview, key, atts) in jobs {
            envelopes.push(build_envelope(
                ks,
                &owner,
                &preview,
                &recipient_mime,
                &key,
                atts,
            )?);
        }
        let mut copies = Vec::new();
        if let Some(plaintext) = forward_plain {
            for (read_delegation_id, recipient_account_id, armored) in forward_targets {
                match ks.encrypt_to_keys(EncryptToKeysArgs {
                    account_id: owner.clone(),
                    scope: MailScope::Storage,
                    recipient_public_keys_armored: vec![armored],
                    plaintext: plaintext.clone(),
                    sign_with_vault_key: true,
                    alias_id: alias_id.clone(),
                }) {
                    EncryptToKeysResponse::Ok { armored, .. } => copies.push(ForwardCopy {
                        read_delegation_id,
                        recipient_account_id,
                        encrypted_message: armored,
                    }),
                    EncryptToKeysResponse::Err { code: "locked", .. } => {
                        return Err(SendError::Locked { alias: false });
                    }
                    EncryptToKeysResponse::Err { .. } => {
                        return Err(SendError::Encrypt(EncryptStage::Keystore));
                    }
                }
            }
        }
        Ok((sent, envelopes, copies))
    })
    .await
    .map_err(|_| SendError::Encrypt(EncryptStage::Keystore))??;
    let (sent, envelopes, copies) = sealed;

    let from = input.from_email.clone().or(Some(account.email.clone()));
    let req = InternalSendRequest {
        idempotency_key: uuid::Uuid::new_v4().to_string(),
        schema_version: 1,
        source: "internal",
        sent,
        recipients: targets
            .into_iter()
            .zip(envelopes)
            .map(|(t, envelope)| SendRecipient {
                account_id: t.account_id,
                envelope,
                address: Some(t.address),
            })
            .collect(),
        external_message_id: Some(external_message_id),
        in_reply_to_message_id: input.in_reply_to_message_id.clone(),
        in_reply_to_header: input.in_reply_to_header.clone(),
        references: (!input.references.is_empty()).then(|| input.references.clone()),
        scheduled_at: input.scheduled_at.clone(),
        forward_reply_to: (!copies.is_empty()).then(|| from.clone()).flatten(),
        forward_copies: (!copies.is_empty()).then_some(copies),
        from,
    };
    send::send_internal(core.api(), account_id, &req)
        .await
        .map_err(|e| SendError::from_api(&e))
}
