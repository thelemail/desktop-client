use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use thelemail_store::import_files::{self as stored, ImportFile};
use tokio::sync::watch;

use super::{Failure, FileStatus, ImportError, ImportItem, ImportSnapshot, import_eml};
use crate::Core;
use crate::send::keys::sha256_b64;

const PENDING: &str = "pending";
const DONE: &str = "done";
const DUPLICATE: &str = "duplicate";
const FAILED: &str = "failed";
const FILE_CONCURRENCY: usize = 3;

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

fn item(row: ImportFile) -> ImportItem {
    let status = match row.status.as_str() {
        DONE => FileStatus::Imported,
        DUPLICATE => FileStatus::Duplicate,
        FAILED => FileStatus::Failed,
        _ => FileStatus::Queued,
    };
    ImportItem {
        failure: (status == FileStatus::Failed)
            .then(|| Failure::from_code(row.error.as_deref().unwrap_or_default())),
        id: row.id,
        name: row.name,
        size: u64::try_from(row.size).unwrap_or(0),
        status,
    }
}

fn load(core: &Core, account_id: &str, batch: &watch::Sender<ImportSnapshot>) -> bool {
    if batch.borrow().loaded {
        return true;
    }
    match core.mirror().with_conn(account_id, |conn| {
        stored::all(conn).map_err(|e| e.to_string())
    }) {
        Ok(rows) => {
            batch.send_modify(|s| {
                s.items = rows.into_iter().map(item).collect();
                s.loaded = true;
            });
            true
        }
        Err(err) => {
            tracing::debug!("import: queue not loaded: {err}");
            false
        }
    }
}

pub fn watch(core: &Core, account_id: &str) -> watch::Receiver<ImportSnapshot> {
    let batch = core.imports().batch(account_id);
    load(core, account_id, &batch);
    batch.subscribe()
}

fn set_status(batch: &watch::Sender<ImportSnapshot>, id: &str, status: FileStatus) {
    batch.send_modify(|s| {
        if let Some(item) = s.items.iter_mut().find(|i| i.id == id) {
            item.status = status;
            item.failure = None;
        }
    });
}

pub fn add_files(
    core: &Core,
    account_id: &str,
    files: Vec<(String, Vec<u8>)>,
) -> Result<usize, String> {
    let batch = core.imports().batch(account_id);
    if !load(core, account_id, &batch) {
        return Err("mirror is not open".to_owned());
    }
    let mut added = 0;
    for (name, bytes) in files {
        let id = hex::encode(Sha256::digest(&bytes));
        let known = batch
            .borrow()
            .items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.status);
        if known.is_some_and(|s| s != FileStatus::Failed) {
            continue;
        }
        let row = ImportFile {
            id: id.clone(),
            name: name.clone(),
            size: bytes.len() as i64,
            content_hash: sha256_b64(&bytes),
            has_bytes: true,
            status: PENDING.to_owned(),
            error: None,
            message_id: None,
            added_at: now(),
        };
        core.mirror().with_conn(account_id, |conn| {
            stored::queue(conn, &row, &bytes, PENDING, row.added_at).map_err(|e| e.to_string())
        })?;
        let size = bytes.len() as u64;
        batch.send_modify(|s| match s.items.iter_mut().find(|i| i.id == id) {
            Some(item) => {
                item.name = name;
                item.status = FileStatus::Queued;
                item.failure = None;
            }
            None => s.items.push(ImportItem {
                id,
                name,
                size,
                status: FileStatus::Queued,
                failure: None,
            }),
        });
        added += 1;
    }
    Ok(added)
}

fn finish(
    core: &Core,
    account_id: &str,
    batch: &watch::Sender<ImportSnapshot>,
    id: &str,
    status: FileStatus,
    failure: Option<Failure>,
    message_id: Option<&str>,
) {
    let stored_status = match status {
        FileStatus::Imported => DONE,
        FileStatus::Duplicate => DUPLICATE,
        _ => FAILED,
    };
    let code = failure.as_ref().map(Failure::code);
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::finish(conn, id, stored_status, code.as_deref(), message_id, now())
            .map_err(|e| e.to_string())
    }) {
        tracing::warn!("import: outcome not stored: {err}");
    }
    batch.send_modify(|s| {
        if let Some(item) = s.items.iter_mut().find(|i| i.id == id) {
            item.status = status;
            item.failure = failure;
        }
    });
}

struct Run {
    queue: Mutex<VecDeque<String>>,
    aborted: AtomicBool,
    imported: AtomicBool,
}

async fn process(
    core: &Arc<Core>,
    account_id: &str,
    batch: &watch::Sender<ImportSnapshot>,
    run: &Run,
    id: &str,
) {
    set_status(batch, id, FileStatus::Importing);
    let bytes = core.mirror().with_conn(account_id, |conn| {
        stored::bytes(conn, id).map_err(|e| e.to_string())
    });
    let bytes = match bytes {
        Ok(Some(bytes)) => bytes,
        Ok(None) => {
            finish(
                core,
                account_id,
                batch,
                id,
                FileStatus::Failed,
                Some(Failure::FileUnavailable),
                None,
            );
            return;
        }
        Err(err) => {
            tracing::debug!("import: bytes not readable: {err}");
            run.aborted.store(true, Ordering::Relaxed);
            set_status(batch, id, FileStatus::Queued);
            return;
        }
    };
    match import_eml(core, account_id, Arc::new(bytes)).await {
        Ok(response) => {
            let status = if response.existing {
                FileStatus::Duplicate
            } else {
                run.imported.store(true, Ordering::Relaxed);
                FileStatus::Imported
            };
            finish(
                core,
                account_id,
                batch,
                id,
                status,
                None,
                Some(&response.message_id),
            );
        }
        Err(ImportError::Locked) => {
            run.aborted.store(true, Ordering::Relaxed);
            set_status(batch, id, FileStatus::Queued);
        }
        Err(err) => {
            tracing::warn!("import: file failed: {err:?}");
            finish(
                core,
                account_id,
                batch,
                id,
                FileStatus::Failed,
                Some(Failure::of(&err)),
                None,
            );
        }
    }
}

async fn worker(
    core: &Arc<Core>,
    account_id: &str,
    batch: &watch::Sender<ImportSnapshot>,
    run: &Run,
) {
    loop {
        if run.aborted.load(Ordering::Relaxed) {
            return;
        }
        let Some(id) = run.queue.lock().expect("import queue").pop_front() else {
            return;
        };
        process(core, account_id, batch, run, &id).await;
    }
}

pub async fn run(core: &Arc<Core>, account_id: &str) {
    let batch = core.imports().batch(account_id);
    if !load(core, account_id, &batch) {
        return;
    }
    let started = batch.send_if_modified(|s| {
        if s.running {
            return false;
        }
        s.running = true;
        s.locked = false;
        true
    });
    if !started {
        return;
    }
    let queued: VecDeque<String> = batch
        .borrow()
        .items
        .iter()
        .filter(|i| i.status == FileStatus::Queued)
        .map(|i| i.id.clone())
        .collect();
    let run = Run {
        queue: Mutex::new(queued),
        aborted: AtomicBool::new(false),
        imported: AtomicBool::new(false),
    };
    futures_util::future::join_all(
        (0..FILE_CONCURRENCY).map(|_| worker(core, account_id, &batch, &run)),
    )
    .await;
    let aborted = run.aborted.load(Ordering::Relaxed);
    batch.send_modify(|s| {
        s.running = false;
        s.locked = aborted;
    });
    if run.imported.load(Ordering::Relaxed) {
        crate::mirror::poke(core, account_id);
        crate::counts::refresh(core, account_id);
    }
}

pub fn clear_finished(core: &Core, account_id: &str) {
    let batch = core.imports().batch(account_id);
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::clear(conn, &[DONE, DUPLICATE, FAILED]).map_err(|e| e.to_string())
    }) {
        tracing::warn!("import: finished files not cleared: {err}");
        return;
    }
    batch.send_modify(|s| s.items.retain(|i| !i.status.finished()));
}
