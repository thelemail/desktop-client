use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use thelemail_mime::{
    Disposition, ImportAttachment, ImportedEml, MimeArgs, Party, RandomBoundaries, RelatedPart,
    build_mime, message_id_domain, parse_import, remote_image_urls, replace_image_sources,
};
use tokio_util::sync::CancellationToken;

use super::ImportError;
use crate::Core;
use crate::api::attachments::{SlotRequest, SlotRole, request_upload_slots};
use crate::api::import::{
    ImportAttachmentDescriptor, ImportRequest, ImportResponse, ImportedCopy, import_message,
    resolve_bimi,
};
use crate::api::messages::fetch_remote_images;
use crate::api::{ApiError, PutError};
use crate::compose::upload::{Source, frame};
use crate::send::keys::{KeyMaterial, encrypt_to, sender_key, sha256_b64};
use crate::send::preview::{
    MessagePreview, PreviewFlags, PreviewParty, PreviewRecipient, encode, iso_millis, js_prefix,
};

pub const MAX_EML_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_ATTACHMENTS: usize = 100;
const MAX_REMOTE_FETCH: usize = 100;
const SNIPPET_UNITS: usize = 280;
const FALLBACK_FROM: &str = "unknown@import.local";
const SCHEMA_VERSION: u32 = 1;

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open..].find('>') else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push(' ');
        rest = &rest[open + close + 1..];
    }
    out.push_str(rest);
    collapse(&out)
}

pub(crate) fn snippet(eml: &ImportedEml) -> String {
    let base = match (&eml.text, &eml.html) {
        (Some(text), _) => collapse(text),
        (None, Some(html)) => strip_tags(html),
        (None, None) => String::new(),
    };
    js_prefix(&base, SNIPPET_UNITS)
}

pub(crate) fn preview(eml: &ImportedEml, date_ms: i64, bimi: Option<String>) -> MessagePreview {
    let recipient = |kind: &'static str| {
        move |p: &Party| PreviewRecipient {
            display: p.display.clone(),
            address: p.address.clone(),
            kind,
        }
    };
    let mut recipients: Vec<PreviewRecipient> = eml.to.iter().map(recipient("to")).collect();
    recipients.extend(eml.cc.iter().map(recipient("cc")));
    MessagePreview {
        v: 1,
        subject: eml.subject.clone(),
        sender: PreviewParty {
            display: eml.from.display.clone(),
            address: eml.from.address.clone(),
        },
        recipients,
        snippet: snippet(eml),
        display_date: iso_millis(date_ms),
        flags: PreviewFlags {
            imported: true,
            bimi_domain: bimi,
            ..PreviewFlags::default()
        },
        delivered_to: None,
    }
}

async fn inline_remote(
    core: &Arc<Core>,
    account_id: &str,
    html: &str,
    related: &mut Vec<RelatedPart>,
) -> String {
    let urls: Vec<String> = remote_image_urls(html)
        .into_iter()
        .take(MAX_REMOTE_FETCH)
        .collect();
    if urls.is_empty() {
        return html.to_owned();
    }
    let fetched: HashMap<String, (String, Vec<u8>)> =
        match fetch_remote_images(core.api(), account_id, &urls).await {
            Ok(images) => images
                .into_iter()
                .filter_map(|img| {
                    let bytes = STANDARD.decode(img.data_base64).ok()?;
                    Some((img.url, (img.content_type, bytes)))
                })
                .collect(),
            Err(err) => {
                tracing::debug!("import: remote images not fetched: {err:?}");
                return html.to_owned();
            }
        };
    if fetched.is_empty() {
        return html.to_owned();
    }
    let assigned: RefCell<HashMap<String, String>> = RefCell::default();
    let added: RefCell<Vec<RelatedPart>> = RefCell::default();
    let rewritten = replace_image_sources(html, |url| {
        if let Some(cid) = assigned.borrow().get(url) {
            return Some(format!("cid:{cid}"));
        }
        let (content_type, bytes) = fetched.get(url)?;
        let cid = format!("ri-{}@thelemail.import", assigned.borrow().len());
        assigned.borrow_mut().insert(url.to_owned(), cid.clone());
        added.borrow_mut().push(RelatedPart {
            content_id: cid.clone(),
            content_type: content_type.clone(),
            bytes: bytes.clone(),
        });
        Some(format!("cid:{cid}"))
    });
    related.extend(added.into_inner());
    rewritten
}

async fn bimi_domain(core: &Arc<Core>, account_id: &str, from: &str) -> Option<String> {
    let domain = from.split_once('@').map(|(_, d)| d.trim().to_lowercase())?;
    if domain.is_empty() {
        return None;
    }
    if let Some(known) = core.imports().bimi(&domain) {
        return (!known.is_empty()).then_some(known);
    }
    let eligible = resolve_bimi(core.api(), account_id, std::slice::from_ref(&domain))
        .await
        .ok()?
        .into_iter()
        .next()
        .unwrap_or_default();
    core.imports().remember_bimi(&domain, &eligible);
    (!eligible.is_empty()).then_some(eligible)
}

fn slot(ordinal: u32, cipher: &[u8], sha: &str, key: &KeyMaterial) -> SlotRequest {
    SlotRequest {
        slot_id: uuid::Uuid::new_v4().to_string(),
        role: SlotRole::Sender,
        recipient_account_id: None,
        ordinal,
        ciphertext_size_bytes: cipher.len() as u64,
        ciphertext_sha256: sha.to_owned(),
        key_fingerprint: key.fingerprint_b64.clone(),
    }
}

async fn put(core: &Core, account_id: &str, path: &str, cipher: &[u8]) -> Result<(), ImportError> {
    core.api()
        .put_blob(account_id, path, cipher, &|_| {}, &CancellationToken::new())
        .await
        .map(drop)
        .map_err(|err| match err {
            PutError::Api(err) => ImportError::Api(err),
            PutError::Cancelled => ImportError::Api(ApiError::Request),
        })
}

fn missing_grant() -> ImportError {
    ImportError::Api(ApiError::Decode("missing upload grant".to_owned()))
}

struct Sealed {
    cipher: Vec<u8>,
    sha: String,
    is_inline: bool,
    content_id_hash: Option<String>,
}

fn seal_attachments(
    core: &Core,
    account_id: &str,
    key: &KeyMaterial,
    attachments: &[ImportAttachment],
) -> Result<Vec<Sealed>, ImportError> {
    attachments
        .iter()
        .map(|a| {
            let framed = frame(&Source {
                filename: a.filename.clone(),
                content_type: a.mime_type.clone(),
                disposition: if a.is_inline() {
                    Disposition::Inline
                } else {
                    Disposition::Attachment
                },
                content_id: a.content_id.clone(),
                bytes: Arc::new(a.bytes.clone()),
            })
            .map_err(|_| ImportError::Encrypt)?;
            let cipher = encrypt_to(
                core.keystore(),
                account_id,
                &framed,
                &key.public_key_armored,
            )
            .map_err(ImportError::from)?;
            Ok(Sealed {
                sha: sha256_b64(&cipher),
                cipher,
                is_inline: a.is_inline(),
                content_id_hash: a.content_id.as_deref().map(|c| sha256_b64(c.as_bytes())),
            })
        })
        .collect()
}

pub async fn import_eml(
    core: &Arc<Core>,
    account_id: &str,
    raw: Arc<Vec<u8>>,
) -> Result<ImportResponse, ImportError> {
    if raw.len() > MAX_EML_BYTES {
        return Err(ImportError::TooLarge {
            size: raw.len() as u64,
        });
    }
    let parsing = raw.clone();
    let eml = tokio::task::spawn_blocking(move || parse_import(&parsing))
        .await
        .ok()
        .flatten()
        .ok_or(ImportError::Parse)?;
    let (in_body, regular): (Vec<ImportAttachment>, Vec<ImportAttachment>) = eml
        .attachments
        .iter()
        .cloned()
        .partition(ImportAttachment::goes_in_body);
    if regular.len() > MAX_ATTACHMENTS {
        return Err(ImportError::TooManyAttachments {
            count: regular.len(),
        });
    }
    let key = sender_key(core, account_id, None).await?;
    let content_hash = sha256_b64(&raw);
    let mut related: Vec<RelatedPart> = in_body
        .into_iter()
        .filter_map(|a| {
            Some(RelatedPart {
                content_id: a.content_id?,
                content_type: a.mime_type,
                bytes: a.bytes,
            })
        })
        .collect();
    let html = match eml.html.as_deref() {
        Some(html) => Some(inline_remote(core, account_id, html, &mut related).await),
        None => None,
    };
    let date_ms = eml
        .date_ms
        .unwrap_or_else(|| jiff::Timestamp::now().as_millisecond());
    let from_address = if eml.from.address.is_empty() {
        FALLBACK_FROM.to_owned()
    } else {
        eml.from.address.clone()
    };
    let args = MimeArgs {
        from_name: eml.from.display.clone(),
        message_id_domain: Some(message_id_domain(&from_address)),
        from_address,
        to: eml.to.clone(),
        cc: eml.cc.clone(),
        bcc: Vec::new(),
        reply_to: None,
        subject: eml.subject.clone(),
        body: eml.text.clone().unwrap_or_default(),
        body_html: html,
        date_ms,
        message_id: uuid::Uuid::new_v4().to_string(),
        in_reply_to: None,
        references: Vec::new(),
        calendar: None,
        related_parts: related,
        attachments: Vec::new(),
    };
    let bimi = bimi_domain(core, account_id, &eml.from.address).await;
    let preview_bytes = encode(&preview(&eml, date_ms, bimi));

    let worker = core.clone();
    let account = account_id.to_owned();
    let sealing_key = key.clone();
    let (preview_cipher, body_cipher, sealed) = tokio::task::spawn_blocking(move || {
        let body = build_mime(&args, &mut RandomBoundaries);
        let ks = worker.keystore();
        let preview = encrypt_to(
            ks,
            &account,
            &preview_bytes,
            &sealing_key.public_key_armored,
        )?;
        let body = encrypt_to(ks, &account, &body, &sealing_key.public_key_armored)?;
        let sealed = seal_attachments(&worker, &account, &sealing_key, &regular)?;
        Ok::<_, ImportError>((preview, body, sealed))
    })
    .await
    .map_err(|_| ImportError::Encrypt)??;

    let body_sha = sha256_b64(&body_cipher);
    let body_slot = slot(0, &body_cipher, &body_sha, &key);
    let body_grant = request_upload_slots(core.api(), account_id, std::slice::from_ref(&body_slot))
        .await?
        .into_iter()
        .find(|g| g.slot_id == body_slot.slot_id)
        .ok_or_else(missing_grant)?;
    put(core, account_id, &body_grant.put_path, &body_cipher).await?;

    let mut attachments = Vec::with_capacity(sealed.len());
    if !sealed.is_empty() {
        let slots: Vec<SlotRequest> = sealed
            .iter()
            .enumerate()
            .map(|(i, s)| slot(i as u32, &s.cipher, &s.sha, &key))
            .collect();
        let grants = request_upload_slots(core.api(), account_id, &slots).await?;
        for ((ordinal, s), request) in sealed.iter().enumerate().zip(&slots) {
            let grant = grants
                .iter()
                .find(|g| g.slot_id == request.slot_id)
                .ok_or_else(missing_grant)?;
            put(core, account_id, &grant.put_path, &s.cipher).await?;
            attachments.push(ImportAttachmentDescriptor {
                ordinal: ordinal as u32,
                object_key: grant.object_key.clone(),
                ciphertext_size_bytes: s.cipher.len() as u64,
                ciphertext_sha256: s.sha.clone(),
                key_fingerprint: key.fingerprint_b64.clone(),
                is_inline: s.is_inline,
                content_id_hash: s.content_id_hash.clone(),
            });
        }
    }

    let request = ImportRequest {
        schema_version: SCHEMA_VERSION,
        stored_at: iso_millis(date_ms),
        external_message_id: eml.message_id.clone(),
        content_hash,
        in_reply_to_header: eml.in_reply_to.clone(),
        references: (!eml.references.is_empty()).then(|| eml.references.clone()),
        sent: ImportedCopy {
            encrypted_preview: STANDARD.encode(&preview_cipher),
            preview_key_fingerprint: key.fingerprint_b64.clone(),
            body_object_key: body_grant.object_key,
            body_key_fingerprint: key.fingerprint_b64.clone(),
            body_sha256: body_sha,
            body_size_bytes: body_cipher.len() as u64,
        },
        attachments,
    };
    Ok(import_message(core.api(), account_id, &request).await?)
}
