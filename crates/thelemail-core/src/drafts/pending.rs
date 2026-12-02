use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use thelemail_mime::Disposition;
use thelemail_store::pending_drafts::{self as stored, PendingDraft};

use super::doc::{Bundle, DraftDoc, DraftError, Saved, parse_doc, save};
use crate::Core;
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
    let mut saved = 0;
    for draft in waiting {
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
