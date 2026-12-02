use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use thelemail_mime::Disposition;
use thelemail_store::pending_drafts::{self as stored, PendingDraft};

use super::doc::{Bundle, DraftDoc, DraftError, Opened, Saved, parse_doc, save};
use crate::Core;
use crate::api::messages::BlobPointer;
use crate::compose::attachments::{content_type_for, read};
use crate::compose::upload::Source;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFile {
    pub path: PathBuf,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub draft_id: String,
    pub doc: DraftDoc,
    pub files: Option<Vec<LocalFile>>,
    pub changed: bool,
    pub revision: i64,
}

static LAST: AtomicI64 = AtomicI64::new(0);

pub fn revision() -> i64 {
    let now = jiff::Timestamp::now().as_microsecond();
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last + 1);
        match LAST.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(seen) => last = seen,
        }
    }
}

fn row(local: &Local) -> Option<PendingDraft> {
    Some(PendingDraft {
        draft_id: local.draft_id.clone(),
        doc: serde_json::to_string(&local.doc).ok()?,
        files: match &local.files {
            Some(files) => Some(serde_json::to_string(files).ok()?),
            None => None,
        },
        changed: local.changed,
        revision: local.revision,
        updated_at: jiff::Timestamp::now().as_millisecond(),
    })
}

fn local(row: PendingDraft) -> Option<Local> {
    Some(Local {
        doc: parse_doc(row.doc.as_bytes()).ok()?,
        files: match row.files {
            Some(files) => Some(serde_json::from_str(&files).ok()?),
            None => None,
        },
        draft_id: row.draft_id,
        changed: row.changed,
        revision: row.revision,
    })
}

pub fn keep(core: &Core, account_id: &str, draft: &Local) -> Result<bool, String> {
    let row = row(draft).ok_or("draft not serializable")?;
    core.mirror().with_conn(account_id, |conn| {
        stored::put(conn, &row).map_err(|e| e.to_string())
    })
}

pub fn settle(core: &Core, account_id: &str, draft_id: &str, revision: i64) {
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::settle(conn, draft_id, revision).map_err(|e| e.to_string())
    }) {
        tracing::debug!("drafts: local copy not cleared: {err}");
    }
}

pub fn forget(core: &Core, account_id: &str, draft_id: &str) {
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::remove(conn, draft_id).map_err(|e| e.to_string())
    }) {
        tracing::debug!("drafts: local copy not removed: {err}");
    }
}

pub fn get(core: &Core, account_id: &str, draft_id: &str) -> Option<Local> {
    core.mirror()
        .with_conn(account_id, |conn| {
            stored::get(conn, draft_id).map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
        .and_then(local)
}

pub fn all(core: &Core, account_id: &str) -> Vec<Local> {
    core.mirror()
        .with_conn(account_id, |conn| {
            stored::all(conn).map_err(|e| e.to_string())
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(local)
        .collect()
}

fn reread(files: &[LocalFile]) -> Option<Vec<Source>> {
    files
        .iter()
        .map(|f| {
            let bytes = read(&f.path).ok()?;
            Some(Source {
                content_type: content_type_for(&f.name).to_owned(),
                filename: f.name.clone(),
                disposition: Disposition::Attachment,
                content_id: None,
                bytes: Arc::new(bytes),
            })
        })
        .collect()
}

pub async fn bundle_for(draft: &Local) -> Bundle {
    if !draft.changed {
        return Bundle::Keep(draft.doc.attachments.clone());
    }
    let Some(files) = draft.files.clone() else {
        return Bundle::Keep(draft.doc.attachments.clone());
    };
    match tokio::task::spawn_blocking(move || reread(&files)).await {
        Ok(Some(sources)) => Bundle::Replace(sources),
        _ => Bundle::Keep(draft.doc.attachments.clone()),
    }
}

pub async fn persist(
    core: &Arc<Core>,
    account_id: &str,
    draft: &Local,
    bundle: &Bundle,
) -> Result<Saved, DraftError> {
    let saved = save(core, account_id, &draft.draft_id, &draft.doc, bundle).await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let id = draft.draft_id.clone();
    let revision = draft.revision;
    let _ = tokio::task::spawn_blocking(move || settle(&worker, &account, &id, revision)).await;
    Ok(saved)
}

pub async fn recover(core: &Arc<Core>, account_id: &str) -> usize {
    let worker = core.clone();
    let account = account_id.to_owned();
    let waiting = tokio::task::spawn_blocking(move || all(&worker, &account))
        .await
        .unwrap_or_default();
    let removed = core.drafts().removed(account_id);
    let mut saved = 0;
    for draft in waiting {
        if removed.contains(&draft.draft_id) {
            let worker = core.clone();
            let account = account_id.to_owned();
            let id = draft.draft_id.clone();
            let _ = tokio::task::spawn_blocking(move || forget(&worker, &account, &id)).await;
            continue;
        }
        if core.drafts().is_open(account_id, &draft.draft_id) {
            continue;
        }
        let bundle = bundle_for(&draft).await;
        match persist(core, account_id, &draft, &bundle).await {
            Ok(_) => saved += 1,
            Err(err) => tracing::debug!("drafts: local copy kept, server save failed: {err}"),
        }
    }
    saved
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Files {
    None,
    Saved(Vec<Source>),
    Unsaved {
        files: Vec<LocalFile>,
        sources: Vec<Source>,
    },
    Unrestored(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reopened {
    pub doc: DraftDoc,
    pub files: Files,
    pub unsaved: bool,
}

async fn server_files(
    core: &Arc<Core>,
    account_id: &str,
    pointer: Option<&crate::api::messages::BlobPointer>,
    metas: &[super::doc::DraftAttachmentMeta],
) -> Files {
    if metas.is_empty() {
        return Files::None;
    }
    let names = || metas.iter().map(|m| m.filename.clone()).collect();
    let Some(pointer) = pointer else {
        return Files::Unrestored(names());
    };
    match super::bundle::restore(core, account_id, pointer, metas).await {
        Ok(sources) => Files::Saved(sources),
        Err(err) => {
            tracing::debug!("drafts: attachments not restored: {err}");
            Files::Unrestored(names())
        }
    }
}

pub async fn reopen(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
) -> Result<Reopened, DraftError> {
    let worker = core.clone();
    let account = account_id.to_owned();
    let id = draft_id.to_owned();
    let waiting = tokio::task::spawn_blocking(move || get(&worker, &account, &id))
        .await
        .ok()
        .flatten();
    let server = super::doc::open(core, account_id, draft_id).await;
    let Some(draft) = waiting else {
        let opened = server?;
        let files = server_files(
            core,
            account_id,
            opened.bundle.as_ref(),
            &opened.doc.attachments,
        )
        .await;
        return Ok(Reopened {
            doc: opened.doc,
            files,
            unsaved: false,
        });
    };
    let fresh = match (&draft.files, draft.changed) {
        (Some(files), true) => {
            let files = files.clone();
            tokio::task::spawn_blocking(move || reread(&files).map(|s| (files, s)))
                .await
                .ok()
                .flatten()
        }
        _ => None,
    };
    let mut doc = draft.doc;
    let files = match fresh {
        Some((files, sources)) => Files::Unsaved { files, sources },
        None => {
            let pointer = adopt_server_files(&mut doc, server.ok());
            server_files(core, account_id, pointer.as_ref(), &doc.attachments).await
        }
    };
    Ok(Reopened {
        doc,
        files,
        unsaved: true,
    })
}

pub(crate) fn adopt_server_files(
    doc: &mut DraftDoc,
    server: Option<Opened>,
) -> Option<BlobPointer> {
    let opened = server?;
    doc.attachments = opened.doc.attachments;
    opened.bundle
}
