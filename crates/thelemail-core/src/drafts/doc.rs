use std::sync::Arc;

use serde::{Deserialize, Serialize};
use thelemail_render::snippet_source;

use crate::Core;
use crate::api::drafts::{
    self as api, AttachmentsAction, AttachmentsChange, DraftRequest, DraftSummary,
};
use crate::api::messages::BlobPointer;
use crate::api::{ApiError, Call};
use crate::compose::contacts::RecipientChip;
use crate::compose::upload::Source;
use crate::send::SendError;
use crate::send::dispatch::reload_account_keys;
use crate::send::keys::{build_envelope, sender_key};
use crate::send::preview::{PreviewParty, PreviewRecipient, iso_millis};

pub const DRAFT_SCHEMA_VERSION: u32 = 1;
pub const DRAFT_DOC_VERSION: u32 = 2;
const SNIPPET_UNITS: usize = 280;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftFrom {
    pub email: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftRecipient {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftReply {
    pub source: String,
    pub seed: String,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote_removed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftAttachmentMeta {
    pub filename: String,
    pub mime: String,
    pub size: u64,
    pub disposition: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
    pub offset: u64,
    pub length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftDoc {
    pub v: u32,
    pub from: DraftFrom,
    #[serde(default)]
    pub to: Vec<DraftRecipient>,
    #[serde(default)]
    pub cc: Vec<DraftRecipient>,
    #[serde(default)]
    pub bcc: Vec<DraftRecipient>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub body_html: String,
    #[serde(default)]
    pub body_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_header: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<DraftReply>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachmentMeta>,
}

pub fn recipients(chips: &[RecipientChip]) -> Vec<DraftRecipient> {
    chips
        .iter()
        .filter(|c| !c.email.trim().is_empty())
        .map(|c| DraftRecipient {
            name: (!c.name.is_empty()).then(|| c.name.clone()),
            address: c.email.clone(),
        })
        .collect()
}

pub fn is_worth_saving(doc: &DraftDoc, forward: bool) -> bool {
    let anyone = !doc.to.is_empty() || !doc.cc.is_empty() || !doc.bcc.is_empty();
    let body = !doc.body_text.trim().is_empty();
    if forward {
        return anyone || body;
    }
    anyone || !doc.subject.trim().is_empty() || body
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftLoad {
    Loading,
    Failed,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftSaveStatus {
    Loading,
    LoadFailed,
    Idle,
    Unsaved,
    Saving,
    Saved,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftSaveFacts {
    pub load: DraftLoad,
    pub saving: bool,
    pub failed: bool,
    pub dirty: bool,
    pub persisted: bool,
}

pub fn autosave_allowed(load: DraftLoad, sending: bool) -> bool {
    load == DraftLoad::Ready && !sending
}

pub fn draft_save_status(f: DraftSaveFacts) -> DraftSaveStatus {
    match f.load {
        DraftLoad::Loading => DraftSaveStatus::Loading,
        DraftLoad::Failed => DraftSaveStatus::LoadFailed,
        DraftLoad::Ready if f.saving => DraftSaveStatus::Saving,
        DraftLoad::Ready if f.failed => DraftSaveStatus::Failed,
        DraftLoad::Ready if f.dirty => DraftSaveStatus::Unsaved,
        DraftLoad::Ready if f.persisted => DraftSaveStatus::Saved,
        DraftLoad::Ready => DraftSaveStatus::Idle,
    }
}

pub fn may_close(f: DraftSaveFacts) -> bool {
    if f.load != DraftLoad::Ready {
        return true;
    }
    !f.saving && !f.failed && !f.dirty
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Close,
    Stay,
    Ask,
}

pub fn closing(f: DraftSaveFacts, kept: bool) -> Closing {
    if may_close(f) || (!f.saving && f.failed && (kept || !f.dirty)) {
        Closing::Close
    } else if f.failed && !f.saving {
        Closing::Ask
    } else {
        Closing::Stay
    }
}

#[derive(Serialize)]
struct ReplyFlag<'a> {
    source: &'a str,
    mode: &'a str,
}

#[derive(Serialize, Default)]
struct DraftFlags<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<ReplyFlag<'a>>,
}

#[derive(Serialize)]
struct DraftPreview<'a> {
    v: u8,
    subject: &'a str,
    sender: PreviewParty,
    recipients: Vec<PreviewRecipient>,
    snippet: String,
    display_date: String,
    flags: DraftFlags<'a>,
}

fn js_prefix(s: &str, max_units: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in s.chars() {
        units += c.len_utf16();
        if units > max_units {
            break;
        }
        out.push(c);
    }
    out
}

pub fn draft_preview(doc: &DraftDoc, now_ms: i64) -> Vec<u8> {
    let party = |kind: &'static str| {
        move |r: &DraftRecipient| PreviewRecipient {
            display: r.name.clone().unwrap_or_default(),
            address: r.address.clone(),
            kind,
        }
    };
    let mut recipients: Vec<PreviewRecipient> = doc.to.iter().map(party("to")).collect();
    recipients.extend(doc.cc.iter().map(party("cc")));
    recipients.extend(doc.bcc.iter().map(party("bcc")));
    let preview = DraftPreview {
        v: 1,
        subject: &doc.subject,
        sender: PreviewParty {
            display: doc.from.name.clone(),
            address: doc.from.email.clone(),
        },
        recipients,
        snippet: js_prefix(&snippet_source(&doc.body_text), SNIPPET_UNITS),
        display_date: iso_millis(now_ms),
        flags: DraftFlags {
            reply: doc.reply.as_ref().map(|r| ReplyFlag {
                source: &r.source,
                mode: &r.mode,
            }),
        },
    };
    serde_json::to_vec(&preview).expect("draft preview json")
}

#[derive(Debug, thiserror::Error)]
pub enum DraftError {
    #[error("draft send key: {0}")]
    Send(#[from] SendError),
    #[error("draft api: {0}")]
    Api(#[from] ApiError),
    #[error("draft decrypt: {0}")]
    Decrypt(&'static str),
    #[error("draft document")]
    Document,
    #[error("draft attachments bundle")]
    Bundle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bundle {
    Keep(Vec<DraftAttachmentMeta>),
    Clear,
    Replace(Vec<Source>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub summary: DraftSummary,
    pub metas: Vec<DraftAttachmentMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub doc: DraftDoc,
    pub bundle: Option<BlobPointer>,
}

async fn put_once(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
    doc: &DraftDoc,
    bundle: &Bundle,
) -> Result<Saved, DraftError> {
    let key = sender_key(core, account_id, None).await?;
    let mut doc = doc.clone();
    let attachments = match bundle {
        Bundle::Keep(metas) => {
            doc.attachments = metas.clone();
            None
        }
        Bundle::Clear => {
            doc.attachments.clear();
            Some(AttachmentsChange {
                action: AttachmentsAction::Clear,
                upload_id: None,
                count: None,
            })
        }
        Bundle::Replace(sources) if sources.is_empty() => {
            doc.attachments.clear();
            Some(AttachmentsChange {
                action: AttachmentsAction::Clear,
                upload_id: None,
                count: None,
            })
        }
        Bundle::Replace(sources) => {
            let (upload_id, metas) =
                super::bundle::upload(core, account_id, draft_id, sources).await?;
            doc.attachments = metas;
            Some(AttachmentsChange {
                action: AttachmentsAction::Replace,
                upload_id: Some(upload_id),
                count: Some(sources.len() as u32),
            })
        }
    };
    let doc_bytes = serde_json::to_vec(&doc).map_err(|_| DraftError::Document)?;
    let preview = draft_preview(&doc, jiff::Timestamp::now().as_millisecond());
    let worker = core.clone();
    let account = account_id.to_owned();
    let sealed = tokio::task::spawn_blocking(move || {
        build_envelope(
            worker.keystore(),
            &account,
            &preview,
            &doc_bytes,
            &key,
            Vec::new(),
        )
    })
    .await
    .map_err(|_| DraftError::Send(SendError::Locked { alias: false }))??;
    let req = DraftRequest {
        schema_version: DRAFT_SCHEMA_VERSION,
        sealed,
        attachments,
    };
    let summary = api::put(core.api(), account_id, draft_id, &req).await?;
    Ok(Saved {
        summary,
        metas: doc.attachments,
    })
}

fn stale(err: &DraftError) -> bool {
    match err {
        DraftError::Send(SendError::AccountKeyStale) => true,
        DraftError::Api(err) => matches!(SendError::from_api(err), SendError::AccountKeyStale),
        _ => false,
    }
}

pub async fn save(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
    doc: &DraftDoc,
    bundle: &Bundle,
) -> Result<Saved, DraftError> {
    let saved = match put_once(core, account_id, draft_id, doc, bundle).await {
        Err(err) if stale(&err) => {
            reload_account_keys(core, account_id).await?;
            put_once(core, account_id, draft_id, doc, bundle).await
        }
        other => other,
    }?;
    Ok(saved)
}

pub fn parse_doc(plaintext: &[u8]) -> Result<DraftDoc, DraftError> {
    let mut doc: DraftDoc = serde_json::from_slice(plaintext).map_err(|_| DraftError::Document)?;
    if doc.v != DRAFT_DOC_VERSION {
        doc.attachments.clear();
    }
    Ok(doc)
}

pub async fn open(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
) -> Result<Opened, DraftError> {
    let detail = api::get(core.api(), account_id, draft_id).await?;
    let url = core
        .net()
        .config()
        .api_base
        .join(&detail.body.path)
        .map_err(|_| DraftError::Document)?;
    let resp = core
        .api()
        .send(account_id, Call::blob(url.to_string()))
        .await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let plain = tokio::task::spawn_blocking(move || {
        worker.keystore().decrypt_bytes(&account, &resp.body, None)
    })
    .await
    .map_err(|_| DraftError::Decrypt("locked"))?
    .map_err(DraftError::Decrypt)?;
    let doc = parse_doc(&plain)?;
    let bundle = detail
        .attachments_bundle
        .filter(|_| !doc.attachments.is_empty());
    Ok(Opened { doc, bundle })
}

pub async fn delete(core: &Arc<Core>, account_id: &str, draft_id: &str) -> Result<(), DraftError> {
    super::discard(core, account_id, draft_id).await
}

pub fn new_draft_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests;
