use std::sync::Arc;

use thelemail_store::list::MirrorMessage;

use super::row::{self, MailRow, Preview, PreviewRecipient, PreviewSender};
use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{self, AttachmentDetail, AttestedSender, BlobPointer, MessageDetail};

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadEntry {
    pub row: MailRow,
    pub me: bool,
    pub delivered_to: Option<String>,
    pub external_message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadView {
    pub root: Option<String>,
    pub seed: String,
    pub entries: Vec<ThreadEntry>,
    pub details: Vec<MessageDetail>,
    pub rsvp_status: Option<String>,
    pub rsvp_event_uid: Option<String>,
    pub external_message_id: Option<String>,
    pub references: Vec<String>,
    pub from_mirror: bool,
}

fn detail_from_mirror(m: &MirrorMessage) -> MessageDetail {
    MessageDetail {
        id: m.id.clone(),
        direction: m.direction.clone(),
        source: m.source.clone(),
        stored_at: m.stored_at.clone(),
        encrypted_preview: None,
        mailbox_state: m.mailbox_state.clone(),
        starred: m.starred,
        read: m.read,
        snoozed_until: None,
        thread_root_id: m.thread_root_id.clone(),
        thread_count: None,
        folder_id: m.folder_id.clone(),
        returns_to_archive: m.returns_to_archive,
        label_ids: serde_json::from_str(&m.labels_json).unwrap_or_default(),
        attachments: m
            .attachments
            .iter()
            .map(|a| AttachmentDetail {
                id: a.id.clone(),
                ordinal: a.ordinal,
                pointer: BlobPointer {
                    path: a.pointer_path.clone(),
                    size_bytes: a.pointer_size,
                    sha256: a.pointer_sha256.clone(),
                    key_fingerprint: a.key_fingerprint.clone(),
                },
                is_inline: a.is_inline,
            })
            .collect(),
        encrypted: m.encrypted,
        signature_status: m.signature_status.clone(),
        signer_key_fingerprint: m.signer_key_fingerprint.clone(),
        signer_delegation_id: m.signer_delegation_id.clone(),
        sent_via_alias_id: None,
        sent_by_account_id: None,
        attested_sender: m
            .attested_sender_address
            .clone()
            .map(|address| AttestedSender { address }),
        external_message_id: m.external_message_id.clone(),
        in_reply_to: m.in_reply_to.clone(),
        references: Vec::new(),
        rsvp_status: None,
        rsvp_event_uid: None,
    }
}

fn preview_from_mirror(m: &MirrorMessage) -> Preview {
    let recipients: Vec<String> = serde_json::from_str(&m.recipients_json).unwrap_or_default();
    Preview {
        subject: m.subject.clone(),
        sender: PreviewSender {
            display: m.sender_display.clone(),
            address: m.sender_address.clone(),
        },
        recipients: recipients
            .into_iter()
            .map(|address| PreviewRecipient {
                display: String::new(),
                address,
                kind: "to".to_owned(),
            })
            .collect(),
        snippet: m.snippet.clone(),
        delivered_to: m.delivered_to.clone(),
        reply_to: serde_json::from_str(&m.reply_to_json).unwrap_or(serde_json::Value::Null),
        ..Preview::default()
    }
}

fn entry(detail: &MessageDetail, preview: &Preview, cached: bool) -> ThreadEntry {
    let row = MailRow::from_item(&detail.as_list_item(), preview);
    ThreadEntry {
        me: detail.direction == "sent",
        row,
        delivered_to: (!preview.delivered_to.is_empty()).then(|| preview.delivered_to.clone()),
        external_message_id: detail.external_message_id.clone(),
        in_reply_to: detail.in_reply_to.clone(),
        cached,
    }
}

fn sealed_entry(detail: &MessageDetail, code: &str) -> ThreadEntry {
    tracing::warn!("thread: preview of {} not opened: {code}", detail.id);
    ThreadEntry {
        me: detail.direction == "sent",
        row: MailRow::fallback(&detail.as_list_item(), code),
        delivered_to: None,
        external_message_id: detail.external_message_id.clone(),
        in_reply_to: detail.in_reply_to.clone(),
        cached: false,
    }
}

pub async fn cached(core: &Arc<Core>, account_id: &str, message_id: &str) -> Option<ThreadView> {
    let mirrored = {
        let core = core.clone();
        let (account, id) = (account_id.to_owned(), message_id.to_owned());
        tokio::task::spawn_blocking(move || core.mirror().thread(&account, &id))
            .await
            .ok()?
            .ok()?
    };
    if !mirrored.iter().any(|m| m.id == message_id) {
        return None;
    }
    let details = mirrored.iter().map(detail_from_mirror).collect();
    assemble(core, account_id, message_id, None, details, mirrored)
        .await
        .ok()
        .flatten()
}

pub async fn hydrate(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
) -> Result<Option<ThreadView>, ApiError> {
    match messages::thread(core.api(), account_id, message_id).await {
        Ok(thread) => {
            assemble(
                core,
                account_id,
                message_id,
                Some(thread.thread_root_id),
                thread.items,
                Vec::new(),
            )
            .await
        }
        Err(err) => {
            let mirrored = core
                .mirror()
                .thread(account_id, message_id)
                .unwrap_or_default();
            if mirrored.is_empty() {
                return Err(err);
            }
            let details = mirrored.iter().map(detail_from_mirror).collect();
            assemble(core, account_id, message_id, None, details, mirrored).await
        }
    }
}

async fn assemble(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    root: Option<String>,
    details: Vec<MessageDetail>,
    cached: Vec<MirrorMessage>,
) -> Result<Option<ThreadView>, ApiError> {
    if details.is_empty() {
        return Ok(None);
    }
    let seed = details
        .iter()
        .find(|d| d.id == message_id)
        .or_else(|| details.last())
        .cloned()
        .expect("a thread item");
    let from_mirror = !cached.is_empty();
    let worker = core.clone();
    let account = account_id.to_owned();
    let entries = {
        let details = details.clone();
        tokio::task::spawn_blocking(move || {
            details
                .iter()
                .map(|detail| match cached.iter().find(|m| m.id == detail.id) {
                    Some(m) => entry(detail, &preview_from_mirror(m), true),
                    None => match row::decrypt(
                        worker.keystore(),
                        &account,
                        detail.encrypted_preview.as_deref(),
                    ) {
                        Ok(preview) => entry(detail, &preview, false),
                        Err(code) => sealed_entry(detail, &code),
                    },
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|_| ApiError::Request)?
    };
    let root_key = root
        .clone()
        .or_else(|| seed.thread_root_id.clone())
        .unwrap_or_else(|| seed.id.clone());
    core.mailbox()
        .note_thread_size(account_id, &root_key, details.len() as u64);
    Ok(Some(ThreadView {
        root,
        seed: seed.id.clone(),
        entries,
        rsvp_status: seed.rsvp_status.clone(),
        rsvp_event_uid: seed.rsvp_event_uid.clone(),
        external_message_id: seed.external_message_id.clone(),
        references: seed.references.clone(),
        details,
        from_mirror,
    }))
}
