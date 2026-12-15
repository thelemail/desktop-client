use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use rusqlite::Connection;
use thelemail_embed::recipe::Passage;
use thelemail_embed::{
    AssetId, DIMENSIONS, Failure, MANIFEST, Model, Runtime, SEMANTIC_EPOCH, SourcePart, asset_path,
    encode_half, verify_asset,
};
use thelemail_search::passages::{self as store, LocalPassage, LocalRef, MAX_FAILURES};
use thelemail_search::types::coverage;
use tokio::sync::{Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::Core;

pub const UNAVAILABLE_RETRY: i64 = 7 * 24 * 60 * 60_000;
const PICK: usize = 8;
const IDLE: Duration = Duration::from_secs(60);
const RELEASE_AFTER: Duration = Duration::from_secs(60);
const FETCH_RETRY: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelStatus {
    Off,
    Missing,
    Fetching { loaded: u64, total: u64 },
    Waiting,
    Ready,
    Unavailable(Failure),
}

pub fn model_size() -> u64 {
    MANIFEST.total()
}

pub fn model_id() -> i64 {
    MANIFEST.model_id()
}

pub fn epoch() -> i64 {
    *SEMANTIC_EPOCH
}

struct Loaded {
    model: Model,
    used: Instant,
}

struct Run {
    cancel: CancellationToken,
    wake: Arc<Notify>,
}

pub struct Semantic {
    status: watch::Sender<ModelStatus>,
    model: Arc<Mutex<Option<Loaded>>>,
    failed: Mutex<Option<Failure>>,
    runs: Mutex<HashMap<String, Run>>,
    fetching: tokio::sync::Mutex<()>,
    dir: PathBuf,
}

impl Default for Semantic {
    fn default() -> Self {
        Self::new(crate::paths::data_root().join("models"))
    }
}

impl Semantic {
    pub fn new(dir: PathBuf) -> Self {
        let (status, _) = watch::channel(ModelStatus::Missing);
        Self {
            status,
            model: Arc::new(Mutex::new(None)),
            failed: Mutex::new(None),
            runs: Mutex::new(HashMap::new()),
            fetching: tokio::sync::Mutex::new(()),
            dir,
        }
    }

    pub fn status(&self) -> ModelStatus {
        *self.status.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<ModelStatus> {
        self.status.subscribe()
    }

    fn set(&self, status: ModelStatus) {
        self.status.send_if_modified(|s| {
            let changed = *s != status;
            *s = status;
            changed
        });
    }

    fn present(&self) -> bool {
        [AssetId::TokenizerConfig, AssetId::Tokenizer, AssetId::Model]
            .into_iter()
            .all(|id| {
                std::fs::metadata(asset_path(&self.dir, id))
                    .is_ok_and(|m| m.len() == MANIFEST.asset(id).size)
            })
    }

    fn with_model<T>(
        &self,
        f: impl FnOnce(&mut Model) -> Result<T, Failure>,
    ) -> Result<T, Failure> {
        let mut slot = self.model.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            if let Some(failure) = *self.failed.lock().expect("semantic failure") {
                return Err(failure);
            }
            match Model::load(&runtime(), &self.dir) {
                Ok(model) => {
                    *slot = Some(Loaded {
                        model,
                        used: Instant::now(),
                    });
                    self.set(ModelStatus::Ready);
                    self.reap();
                }
                Err(failure) => {
                    if failure.marks_device() {
                        *self.failed.lock().expect("semantic failure") = Some(failure);
                        self.set(ModelStatus::Unavailable(failure));
                    } else {
                        self.set(ModelStatus::Missing);
                    }
                    return Err(failure);
                }
            }
        }
        let loaded = slot.as_mut().expect("model loaded");
        loaded.used = Instant::now();
        f(&mut loaded.model)
    }

    fn reap(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let slot = Arc::downgrade(&self.model);
        handle.spawn(async move {
            loop {
                tokio::time::sleep(RELEASE_AFTER / 2).await;
                let Some(slot) = slot.upgrade() else {
                    return;
                };
                let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
                match slot.as_ref() {
                    None => return,
                    Some(l) if l.used.elapsed() >= RELEASE_AFTER => {
                        *slot = None;
                        return;
                    }
                    Some(_) => {}
                }
            }
        });
    }

    pub fn query(&self, text: &str) -> Result<[f32; DIMENSIONS], Failure> {
        if !self.present() {
            return Err(Failure::Assets);
        }
        self.with_model(|m| m.query(text))
    }

    pub fn loaded(&self) -> bool {
        self.model
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    fn clear_failure(&self) {
        *self.failed.lock().expect("semantic failure") = None;
    }
}

fn runtime() -> Runtime {
    let library = std::env::var_os("ORT_DYLIB_PATH")
        .map(PathBuf::from)
        .or_else(bundled_runtime);
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(1, 4))
        .unwrap_or(1);
    Runtime { library, threads }
}

#[cfg(target_os = "macos")]
fn bundled_runtime() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe
        .parent()?
        .parent()?
        .join("Frameworks")
        .join("libonnxruntime.dylib");
    path.is_file().then_some(path)
}

#[cfg(windows)]
fn bundled_runtime() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("onnxruntime.dll");
    path.is_file().then_some(path)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn bundled_runtime() -> Option<PathBuf> {
    None
}

pub fn enabled(core: &Core) -> bool {
    core.settings().current().meaning_search
}

pub fn available(core: &Core) -> bool {
    let semantic = core.search().semantic();
    enabled(core) && !matches!(semantic.status(), ModelStatus::Unavailable(_)) && semantic.present()
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
}

#[derive(Debug)]
enum FetchError {
    Network,
    Integrity,
    Disk,
}

async fn fetch_asset(
    client: &reqwest::Client,
    origin: &str,
    dir: &Path,
    id: AssetId,
    done: u64,
    total: u64,
    report: &(dyn Fn(u64, u64) + Sync),
) -> Result<(), FetchError> {
    let asset = MANIFEST.asset(id);
    let target = asset_path(dir, id);
    if std::fs::metadata(&target).is_ok_and(|m| m.len() == asset.size) {
        let check = target.clone();
        if tokio::task::spawn_blocking(move || verify_asset(&check, id).is_ok())
            .await
            .unwrap_or(false)
        {
            report(done + asset.size, total);
            return Ok(());
        }
        let _ = std::fs::remove_file(&target);
    }
    let part = dir.join(format!("{}.part", asset.file_name()));
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > asset.size {
        let _ = std::fs::remove_file(&part);
        have = 0;
    }
    if have < asset.size {
        let url = format!("{}{}", origin.trim_end_matches('/'), asset.url_path());
        let mut request = client.get(&url);
        if have > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let response = request.send().await.map_err(|_| FetchError::Network)?;
        let status = response.status();
        let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
        if !resumed && status != reqwest::StatusCode::OK {
            return Err(FetchError::Network);
        }
        if !resumed {
            have = 0;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .map_err(|_| FetchError::Disk)?;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| FetchError::Network)?;
            have += chunk.len() as u64;
            if have > asset.size {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(FetchError::Integrity);
            }
            file.write_all(&chunk).map_err(|_| FetchError::Disk)?;
            report(done + have, total);
        }
        file.sync_all().map_err(|_| FetchError::Disk)?;
    }
    if have != asset.size {
        return Err(FetchError::Network);
    }
    let check = part.clone();
    let verified = tokio::task::spawn_blocking(move || verify_asset(&check, id).is_ok())
        .await
        .unwrap_or(false);
    if !verified {
        let _ = std::fs::remove_file(&part);
        return Err(FetchError::Integrity);
    }
    std::fs::rename(&part, &target).map_err(|_| FetchError::Disk)
}

async fn ensure_assets(core: &Core) -> bool {
    let semantic = core.search().semantic();
    let _guard = semantic.fetching.lock().await;
    if semantic.present() {
        if semantic.status() == ModelStatus::Missing
            || matches!(
                semantic.status(),
                ModelStatus::Fetching { .. } | ModelStatus::Waiting
            )
        {
            semantic.set(ModelStatus::Ready);
        }
        return true;
    }
    if std::fs::create_dir_all(&semantic.dir).is_err() {
        semantic.set(ModelStatus::Waiting);
        return false;
    }
    let Ok(client) = client() else {
        semantic.set(ModelStatus::Waiting);
        return false;
    };
    let origin = core.net().config().web_origin.clone();
    let total = MANIFEST.total();
    let report = |loaded: u64, total: u64| semantic.set(ModelStatus::Fetching { loaded, total });
    report(0, total);
    let mut done = 0;
    for id in [AssetId::TokenizerConfig, AssetId::Tokenizer, AssetId::Model] {
        if let Err(err) =
            fetch_asset(&client, &origin, &semantic.dir, id, done, total, &report).await
        {
            tracing::warn!("search: fetching the meaning model failed: {err:?}");
            semantic.set(ModelStatus::Waiting);
            return false;
        }
        done += MANIFEST.asset(id).size;
    }
    semantic.set(ModelStatus::Ready);
    true
}

pub(crate) trait Index {
    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String>;
}

pub(crate) trait Embedder {
    fn passages(
        &mut self,
        subject: Option<&str>,
        parts: &[SourcePart],
    ) -> Result<Vec<Passage>, Failure>;
    fn vector(&mut self, ids: &[u32]) -> Result<[f32; DIMENSIONS], Failure>;
    fn reset(&mut self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pass {
    Idle,
    Stopped,
    Unavailable(Failure),
    Missing,
}

fn failure_code(failure: Failure) -> i64 {
    match failure {
        Failure::Runtime => 2,
        _ => 1,
    }
}

fn failure_of(code: i64) -> Failure {
    if code == 2 {
        Failure::Runtime
    } else {
        Failure::Memory
    }
}

pub(crate) fn prepare(index: &impl Index, now: i64) -> Result<Option<Failure>, String> {
    index.with(|c| {
        if let Some((since, reason)) = store::unavailable(c)?
            && now - since < UNAVAILABLE_RETRY
        {
            return Ok(Some(failure_of(reason)));
        }
        store::adopt(c, epoch(), model_id())?;
        store::seed(c)?;
        Ok(None)
    })
}

fn embed_one(
    model: &mut dyn Embedder,
    subject: Option<&str>,
    parts: &[SourcePart],
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Vec<LocalPassage>>, Failure> {
    let passages = model.passages(subject, parts)?;
    let mut out = Vec::with_capacity(passages.len());
    for passage in passages {
        if cancelled() {
            return Ok(None);
        }
        let vector = model.vector(&passage.ids)?;
        out.push(LocalPassage {
            field: i64::from(passage.field),
            attachment_id: passage.attachment_id,
            place: passage.place,
            refs: passage
                .refs
                .iter()
                .map(|r| LocalRef {
                    part: r.part,
                    start: r.start as i64,
                    end: r.end as i64,
                })
                .collect(),
            vector: encode_half(&vector),
        });
    }
    Ok(Some(out))
}

pub(crate) fn pass(
    index: &impl Index,
    model: &mut dyn Embedder,
    now: i64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Pass, String> {
    let epoch = epoch();
    loop {
        if cancelled() {
            return Ok(Pass::Stopped);
        }
        let batch = index.with(|c| store::pending(c, PICK))?;
        if batch.is_empty() {
            index.with(store::promote)?;
            return Ok(Pass::Idle);
        }
        let embeddable = |body: i64| body == coverage::COMPLETE || body == coverage::PARTIAL;
        for s in batch.iter().filter(|s| !embeddable(s.body)) {
            let s = *s;
            index.with(move |c| store::mark(c, s.id, s.content_rev, s.body, None))?;
        }
        for s in batch.into_iter().filter(|s| embeddable(s.body)) {
            if cancelled() {
                return Ok(Pass::Stopped);
            }
            let Some(tries) = index.with(move |c| store::begin(c, s.id, s.content_rev))? else {
                continue;
            };
            if tries > MAX_FAILURES {
                index.with(move |c| store::mark(c, s.id, s.content_rev, coverage::FAILED, None))?;
                continue;
            }
            let (subject, parts) = index.with(move |c| store::input(c, s.id))?;
            let embedded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                embed_one(model, subject.as_deref(), &parts, cancelled)
            }));
            let Ok(embedded) = embedded else {
                model.reset();
                index.with(move |c| store::note(c, s.id, "closed"))?;
                continue;
            };
            match embedded {
                Ok(Some(passages)) if !cancelled() => {
                    index.with(move |c| {
                        store::put(c, s.id, s.content_rev, epoch, &passages, None)
                    })?;
                }
                Ok(_) => {
                    index.with(move |c| store::refund(c, s.id))?;
                    return Ok(Pass::Stopped);
                }
                Err(failure @ (Failure::TooMany | Failure::TooLong)) => {
                    index.with(move |c| {
                        store::mark(
                            c,
                            s.id,
                            s.content_rev,
                            coverage::RESOURCE_LIMITED,
                            Some(failure.code()),
                        )
                    })?;
                }
                Err(Failure::Invalid) => {
                    index.with(move |c| store::note(c, s.id, Failure::Invalid.code()))?;
                }
                Err(Failure::Assets) => {
                    index.with(move |c| store::refund(c, s.id))?;
                    return Ok(Pass::Missing);
                }
                Err(failure) => {
                    index.with(move |c| {
                        store::refund(c, s.id)?;
                        store::set_unavailable(c, Some((now, failure_code(failure))))
                    })?;
                    return Ok(Pass::Unavailable(failure));
                }
            }
        }
    }
}

struct AccountIndex {
    core: Arc<Core>,
    account_id: String,
}

impl Index for AccountIndex {
    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        self.core.mirror().with_conn(&self.account_id, |conn| {
            if !thelemail_store::search_db::is_attached(conn) {
                return Err("detached".to_owned());
            }
            f(conn).map_err(|e| e.to_string())
        })
    }
}

struct Shared<'a>(&'a Semantic);

impl Embedder for Shared<'_> {
    fn passages(
        &mut self,
        subject: Option<&str>,
        parts: &[SourcePart],
    ) -> Result<Vec<Passage>, Failure> {
        self.0.with_model(|m| m.passages(subject, parts))
    }

    fn vector(&mut self, ids: &[u32]) -> Result<[f32; DIMENSIONS], Failure> {
        self.0.with_model(|m| m.vector(ids))
    }

    fn reset(&mut self) {
        *self.0.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.0.model.clear_poison();
    }
}

fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

pub fn start(core: &Arc<Core>, account_id: &str) {
    if !enabled(core) {
        core.search().semantic().set(ModelStatus::Off);
        return;
    }
    let semantic = core.search().semantic();
    let wake = Arc::new(Notify::new());
    let cancel = CancellationToken::new();
    {
        let mut runs = semantic.runs.lock().expect("semantic runs");
        if let Some(run) = runs.get(account_id)
            && !run.cancel.is_cancelled()
        {
            run.wake.notify_one();
            return;
        }
        runs.insert(
            account_id.to_owned(),
            Run {
                cancel: cancel.clone(),
                wake: wake.clone(),
            },
        );
    }
    let (core, account_id) = (core.clone(), account_id.to_owned());
    tokio::spawn(async move {
        run(&core, &account_id, cancel, wake.clone()).await;
        let mut runs = core.search().semantic().runs.lock().expect("semantic runs");
        if runs
            .get(&account_id)
            .is_some_and(|r| Arc::ptr_eq(&r.wake, &wake))
        {
            runs.remove(&account_id);
        }
    });
}

pub fn kick(core: &Core, account_id: &str) {
    if let Some(run) = core
        .search()
        .semantic()
        .runs
        .lock()
        .expect("semantic runs")
        .get(account_id)
    {
        run.wake.notify_one();
    }
}

pub fn stop(core: &Core, account_id: &str) {
    if let Some(run) = core
        .search()
        .semantic()
        .runs
        .lock()
        .expect("semantic runs")
        .remove(account_id)
    {
        run.cancel.cancel();
    }
}

pub fn stop_all(core: &Core) {
    let runs: Vec<Run> = core
        .search()
        .semantic()
        .runs
        .lock()
        .expect("semantic runs")
        .drain()
        .map(|(_, r)| r)
        .collect();
    for run in runs {
        run.cancel.cancel();
    }
}

pub fn set_enabled(core: &Arc<Core>, on: bool) {
    if core.settings().edit(|s| s.meaning_search = on)
        && let Err(err) = core.settings().save()
    {
        tracing::warn!("settings: saving failed: {err}");
    }
    if on {
        let semantic = core.search().semantic();
        if semantic.status() == ModelStatus::Off {
            semantic.set(ModelStatus::Missing);
        }
        for account in core.accounts().list() {
            if crate::search_index::attached(core, &account.account_id) {
                start(core, &account.account_id);
            }
        }
    } else {
        stop_all(core);
        let semantic = core.search().semantic();
        *semantic.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
        semantic.set(ModelStatus::Off);
    }
}

pub fn retry(core: &Arc<Core>, account_id: &str) -> Result<(), String> {
    let semantic = core.search().semantic();
    semantic.clear_failure();
    if matches!(semantic.status(), ModelStatus::Unavailable(_)) {
        semantic.set(ModelStatus::Missing);
    }
    clear_mark(&AccountIndex {
        core: core.clone(),
        account_id: account_id.to_owned(),
    })?;
    start(core, account_id);
    Ok(())
}

pub(crate) fn clear_mark(index: &impl Index) -> Result<(), String> {
    index.with(|c| {
        store::set_unavailable(c, None)?;
        store::retry_failed(c).map(|_| ())
    })
}

pub fn unavailable(core: &Arc<Core>, account_id: &str) -> Option<Failure> {
    let index = AccountIndex {
        core: core.clone(),
        account_id: account_id.to_owned(),
    };
    index
        .with(store::unavailable)
        .ok()
        .flatten()
        .filter(|(since, _)| now() - since < UNAVAILABLE_RETRY)
        .map(|(_, reason)| failure_of(reason))
}

async fn sleep(cancel: &CancellationToken, wake: &Notify, wait: Duration) -> bool {
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = wake.notified() => true,
        _ = tokio::time::sleep(wait) => true,
    }
}

async fn run(core: &Arc<Core>, account_id: &str, cancel: CancellationToken, wake: Arc<Notify>) {
    let semantic = core.search().semantic();
    crate::search_share::listed(core, account_id).await;
    loop {
        if cancel.is_cancelled() || !enabled(core) {
            return;
        }
        if !ensure_assets(core).await {
            if !sleep(&cancel, &wake, FETCH_RETRY).await {
                return;
            }
            continue;
        }
        let index = AccountIndex {
            core: core.clone(),
            account_id: account_id.to_owned(),
        };
        let heavy = core.search().heavy.lock().await;
        let blocked = {
            let (core, cancel) = (core.clone(), cancel.clone());
            tokio::task::spawn_blocking(move || {
                let index = AccountIndex {
                    core: core.clone(),
                    account_id: index.account_id,
                };
                if let Some(failure) = prepare(&index, now())? {
                    return Ok(Pass::Unavailable(failure));
                }
                let stopped = || cancel.is_cancelled() || !enabled(&core);
                pass(
                    &index,
                    &mut Shared(core.search().semantic()),
                    now(),
                    &stopped,
                )
            })
            .await
        };
        drop(heavy);
        match blocked {
            Ok(Ok(Pass::Idle)) => {
                crate::search_share::nudge(core, account_id);
            }
            Ok(Ok(Pass::Stopped)) => {
                if cancel.is_cancelled() {
                    return;
                }
                continue;
            }
            Ok(Ok(Pass::Missing)) => continue,
            Ok(Ok(Pass::Unavailable(failure))) => {
                if !matches!(semantic.status(), ModelStatus::Unavailable(_)) {
                    semantic.set(ModelStatus::Unavailable(failure));
                }
                *semantic.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
            Ok(Err(err)) => {
                tracing::debug!("search: meaning index paused: {err}");
                if err == "detached" {
                    return;
                }
            }
            Err(err) => {
                tracing::warn!("search: meaning index task failed: {err}");
                return;
            }
        }
        if !sleep(&cancel, &wake, IDLE).await {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
