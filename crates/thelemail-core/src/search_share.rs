use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use thelemail_keystore::{ArtifactContext, ArtifactKind as Sealed, SearchRefusal, SourceKind};
use thelemail_search::artifact::{self, DOCUMENT_EPOCH};
use thelemail_search::passages::{self as vectors, VectorRow, index as vector_index, upload};
use thelemail_search::share::{self as table, Held, Listed, claim, state};
use thelemail_store::StoreError;
use thelemail_store::share::{self as store, Settlement};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::Core;
use crate::api::search_sync::{
    self as wire, ArtifactKey, ArtifactKind, ArtifactPage, ClaimBatch, ClaimReport,
    DescriptorResponse, DescriptorStatus, FailurePage, FetchStatus, Fetched, NewGeneration,
    Outcome, Registered, Renewal, SyncState, UploadItem, UploadResponse, UploadStatus,
};
use crate::api::{ApiError, ErrorCode};

const ATTEMPTS: usize = 3;
const DOCUMENT_BATCH: i64 = 50;
const VECTOR_BATCH: i64 = 20;
const MAX_FETCH: i64 = 200;
const DESCRIPTOR_BATCH: usize = 50;
const RENEW_BEFORE: i64 = 5 * 60_000;
const FAILED_EVERY: i64 = 10 * 60_000;
const RELIST_EVERY: i64 = 60_000;
const IDLE: Duration = Duration::from_secs(60);
const HOLDING: Duration = Duration::from_secs(2);
const BODY_ATTEMPTS: u32 = 3;
const BACKOFF_MIN: Duration = Duration::from_secs(15);
const BACKOFF_MAX: Duration = Duration::from_secs(10 * 60);
const RELEASE_GRACE: Duration = Duration::from_secs(3);
const FIRST_WAIT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootError {
    Locked,
    Stale,
    Invalid,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealError {
    TooLarge,
    Invalid,
    Unavailable,
}

pub struct Opened<S> {
    pub session: S,
    pub generation_id: String,
    pub bundle: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Offline,
    Locked,
    Regenerate,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Round {
    Busy,
    Holding,
    Idle,
}

pub trait Env: Send + Sync + 'static {
    type Session: Send + Sync + 'static;

    fn state(&self) -> impl Future<Output = Result<SyncState, ApiError>> + Send;
    fn enable(&self) -> impl Future<Output = Result<SyncState, ApiError>> + Send;
    fn register(
        &self,
        generation: NewGeneration,
    ) -> impl Future<Output = Result<Registered, ApiError>> + Send;
    fn list(
        &self,
        generation_id: String,
        after_seq: i64,
        limit: i64,
    ) -> impl Future<Output = Result<ArtifactPage, ApiError>> + Send;
    fn fetch(
        &self,
        generation_id: String,
        keys: Vec<ArtifactKey>,
    ) -> impl Future<Output = Result<Vec<Fetched>, ApiError>> + Send;
    fn upload(
        &self,
        generation_id: String,
        items: Vec<(UploadItem, Vec<u8>)>,
    ) -> impl Future<Output = Result<UploadResponse, ApiError>> + Send;
    fn claim(
        &self,
        generation_id: String,
        kinds: Vec<ArtifactKind>,
        limit: i64,
    ) -> impl Future<Output = Result<ClaimBatch, ApiError>> + Send;
    fn renew(
        &self,
        generation_id: String,
        claim_id: String,
    ) -> impl Future<Output = Result<Renewal, ApiError>> + Send;
    fn release(
        &self,
        generation_id: String,
        claim_id: String,
        items: Vec<ClaimReport>,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;
    fn failed(
        &self,
        generation_id: String,
        after: Option<String>,
    ) -> impl Future<Output = Result<FailurePage, ApiError>> + Send;
    fn descriptors(
        &self,
        ids: Vec<String>,
    ) -> impl Future<Output = Result<DescriptorResponse, ApiError>> + Send;

    fn open_root(
        &self,
        bundle: Option<Vec<u8>>,
    ) -> impl Future<Output = Result<Opened<Self::Session>, RootError>> + Send;
    fn record(&self) -> Option<(String, Vec<u8>)>;
    fn adopt(&self, generation_id: &str, bundle: &[u8]) -> impl Future<Output = bool> + Send;
    fn attach(&self) -> impl Future<Output = bool> + Send;
    fn settled(&self) -> impl Future<Output = ()> + Send;
    fn seal(
        &self,
        session: Arc<Self::Session>,
        context: ArtifactContext,
        payload: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, SealError>> + Send;
    fn open(
        &self,
        session: Arc<Self::Session>,
        context: ArtifactContext,
        artifact: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, SealError>> + Send;

    fn index<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> impl Future<Output = Result<T, String>> + Send;
    fn fetch_body(&self, id: String) -> impl Future<Output = Result<(), String>> + Send;
    fn now(&self) -> i64;
    fn has_model(&self) -> bool;
    fn vectors_changed(&self);
    fn ocr(&self) -> bool;
    fn ocr_changed(&self);
}

struct Live<S> {
    session: Arc<S>,
    generation_id: String,
    limits: wire::Limits,
    full: bool,
}

pub struct Engine<E: Env> {
    env: Arc<E>,
    live: Option<Live<E::Session>>,
    current: Arc<Mutex<Option<String>>>,
    failed_at: i64,
    relisted_at: i64,
    claim_at: i64,
    claim_pause: Duration,
    body_tries: HashMap<String, u32>,
}

fn stop_of(err: &ApiError) -> Stop {
    if let Some(
        ErrorCode::SearchGenerationChanged
        | ErrorCode::SearchSyncDisabled
        | ErrorCode::SearchProductEpochStale
        | ErrorCode::SearchGenerationUsed,
    ) = err.code()
    {
        return Stop::Regenerate;
    }
    match err {
        ApiError::Network
        | ApiError::Server { .. }
        | ApiError::RateLimited { .. }
        | ApiError::Decode(_) => Stop::Offline,
        ApiError::SessionLost | ApiError::Unauthorized(_) => Stop::Locked,
        ApiError::Forbidden(None) => Stop::Offline,
        other => Stop::Failed(other.to_string()),
    }
}

fn index_failed(err: String) -> Stop {
    Stop::Failed(err)
}

fn is_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|u| u.hyphenated().to_string() == id.to_lowercase())
}

fn epoch_of(bundle: &[u8]) -> Option<i64> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Header {
        product_key_epoch: i64,
    }
    serde_json::from_slice::<Header>(bundle)
        .ok()
        .map(|h| h.product_key_epoch)
        .filter(|e| *e >= 1)
}

fn millis(iso: &str) -> Option<i64> {
    iso.parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}

fn document(source_id: &str, content_rev: i64, epoch: i64, extraction_rev: i64) -> ArtifactContext {
    ArtifactContext {
        kind: Sealed::Document,
        source_kind: SourceKind::Message,
        source_id: source_id.to_owned(),
        content_revision: content_rev.max(0) as u64,
        component_epoch: epoch.max(0) as u64,
        extraction_revision: extraction_rev.max(0) as u64,
    }
}

fn vectors_context(
    source_id: &str,
    content_rev: i64,
    epoch: i64,
    extraction_rev: i64,
) -> ArtifactContext {
    ArtifactContext {
        kind: Sealed::Vectors,
        ..document(source_id, content_rev, epoch, extraction_rev)
    }
}

fn listed_row(i: &wire::ArtifactInfo) -> Listed {
    Listed {
        source_id: i.source_id.clone(),
        content_rev: i.content_revision,
        component_epoch: i.component_epoch,
        extraction_rev: i.extraction_revision,
        seq: i.seq,
        length: i.length,
    }
}

fn kind_of(held: i64) -> ArtifactKind {
    match held {
        claim::VECTORS => ArtifactKind::Vectors,
        claim::OCR => ArtifactKind::Ocr,
        _ => ArtifactKind::Document,
    }
}

fn report(held: &Held, outcome: Outcome, reason: Option<String>) -> ClaimReport {
    ClaimReport {
        kind: kind_of(held.kind),
        source_kind: wire::MESSAGE.to_owned(),
        source_id: held.source_id.clone(),
        content_revision: held.content_rev,
        outcome,
        reason,
    }
}

impl<E: Env> Engine<E> {
    pub fn new(env: Arc<E>) -> Self {
        Self {
            env,
            live: None,
            current: Arc::default(),
            failed_at: 0,
            relisted_at: 0,
            claim_at: 0,
            claim_pause: BACKOFF_MIN,
            body_tries: HashMap::new(),
        }
    }

    pub fn generation(&self) -> Option<&str> {
        self.live.as_ref().map(|l| l.generation_id.as_str())
    }

    fn live(&self) -> Result<&Live<E::Session>, Stop> {
        self.live.as_ref().ok_or(Stop::Regenerate)
    }

    async fn index<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, Stop> {
        self.env.index(f).await.map_err(index_failed)
    }

    pub fn forget(&mut self) {
        self.live = None;
        *self.current.lock().expect("search generation") = None;
    }

    fn go_live(&mut self, live: Live<E::Session>) {
        *self.current.lock().expect("search generation") = Some(live.generation_id.clone());
        self.live = Some(live);
    }

    pub async fn resolve(&mut self) -> Result<(), Stop> {
        self.forget();
        let mut state = self.env.state().await.map_err(|e| stop_of(&e))?;
        if !state.enabled {
            state = self.env.enable().await.map_err(|e| stop_of(&e))?;
        }
        let mut mint = false;
        for _ in 0..ATTEMPTS {
            let local = self.env.record();
            if let Some(server) = state.generation.clone()
                && !mint
            {
                let bundle = match &local {
                    Some((generation_id, bundle)) if *generation_id == server.generation_id => {
                        Some(bundle.clone())
                    }
                    _ => base64::engine::general_purpose::STANDARD
                        .decode(&server.bundle)
                        .ok(),
                };
                let Some(bundle) = bundle else {
                    return Err(Stop::Failed("unreadable generation bundle".to_owned()));
                };
                match self.env.open_root(Some(bundle.clone())).await {
                    Ok(opened) if opened.generation_id == server.generation_id => {
                        if !self.env.adopt(&server.generation_id, &bundle).await {
                            return Err(Stop::Failed("saving the generation failed".to_owned()));
                        }
                        self.go_live(Live {
                            session: Arc::new(opened.session),
                            generation_id: server.generation_id,
                            limits: state.limits,
                            full: false,
                        });
                        return Ok(());
                    }
                    Ok(_) => return Err(Stop::Failed("generation mismatch".to_owned())),
                    Err(RootError::Locked) => return Err(Stop::Locked),
                    Err(RootError::Stale) => mint = true,
                    Err(_) => return Err(Stop::Failed("server generation refused".to_owned())),
                }
            }
            let reuse = local.filter(|_| !mint);
            let (opened, bundle) = match reuse {
                Some((generation_id, bundle)) => {
                    match self.env.open_root(Some(bundle.clone())).await {
                        Ok(o) if o.generation_id == generation_id => (o, bundle),
                        Ok(_) | Err(RootError::Stale | RootError::Invalid) => {
                            mint = true;
                            continue;
                        }
                        Err(RootError::Locked) => return Err(Stop::Locked),
                        Err(RootError::Failed) => {
                            return Err(Stop::Failed("opening the search root failed".to_owned()));
                        }
                    }
                }
                None => match self.env.open_root(None).await {
                    Ok(Opened {
                        session,
                        generation_id,
                        bundle: Some(bundle),
                    }) => {
                        if !self.env.adopt(&generation_id, &bundle).await {
                            return Err(Stop::Failed("saving the generation failed".to_owned()));
                        }
                        mint = false;
                        (
                            Opened {
                                session,
                                generation_id,
                                bundle: None,
                            },
                            bundle,
                        )
                    }
                    Ok(_) => return Err(Stop::Failed("no bundle minted".to_owned())),
                    Err(RootError::Locked) => return Err(Stop::Locked),
                    Err(_) => return Err(Stop::Failed("minting a search root failed".to_owned())),
                },
            };
            let Some(epoch) = epoch_of(&bundle) else {
                return Err(Stop::Failed("bundle without an epoch".to_owned()));
            };
            let created = self
                .env
                .register(NewGeneration {
                    generation_id: opened.generation_id.clone(),
                    product_key_epoch: epoch,
                    bundle: base64::engine::general_purpose::STANDARD.encode(&bundle),
                })
                .await;
            match created {
                Ok(Registered::Created(_)) => {
                    self.go_live(Live {
                        session: Arc::new(opened.session),
                        generation_id: opened.generation_id,
                        limits: state.limits,
                        full: false,
                    });
                    return Ok(());
                }
                Ok(Registered::Exists) => {
                    state = self.env.state().await.map_err(|e| stop_of(&e))?;
                }
                Err(err) => match err.code() {
                    Some(ErrorCode::SearchSyncDisabled) => {
                        state = self.env.enable().await.map_err(|e| stop_of(&e))?;
                    }
                    Some(ErrorCode::SearchProductEpochStale | ErrorCode::SearchGenerationUsed) => {
                        mint = true;
                        state.generation = None;
                    }
                    _ => return Err(stop_of(&err)),
                },
            }
        }
        Err(Stop::Failed("the generation did not settle".to_owned()))
    }

    pub async fn relist(&mut self) -> Result<(), Stop> {
        let (generation_id, page_size) = {
            let live = self.live()?;
            (
                live.generation_id.clone(),
                live.limits.page_size.clamp(1, 500),
            )
        };
        loop {
            let cursor = self.index(|c| Ok(table::cursor(c)?)).await?;
            let page = self
                .env
                .list(generation_id.clone(), cursor.after_seq, page_size)
                .await
                .map_err(|e| stop_of(&e))?;
            let usable =
                |i: &&wire::ArtifactInfo| i.source_kind == wire::MESSAGE && is_uuid(&i.source_id);
            let rows: Vec<Listed> = page
                .items
                .iter()
                .filter(usable)
                .filter(|i| i.kind == ArtifactKind::Document)
                .map(listed_row)
                .collect();
            let listed_vectors: Vec<Listed> = page
                .items
                .iter()
                .filter(usable)
                .filter(|i| i.kind == ArtifactKind::Vectors)
                .map(listed_row)
                .collect();
            let next = table::Cursor {
                after_seq: cursor.after_seq.max(page.through_seq),
                complete: cursor.complete || page.complete,
            };
            let advanced = next.after_seq > cursor.after_seq;
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                table::list(&tx, &rows)?;
                vectors::list_vectors(&tx, &listed_vectors)?;
                store::settle_listed(&tx)?;
                table::save_cursor(&tx, next)?;
                tx.commit()?;
                Ok(())
            })
            .await?;
            if page.complete || !advanced {
                self.relisted_at = self.env.now();
                return Ok(());
            }
        }
    }

    pub async fn hydrate(&mut self) -> Result<(), Stop> {
        self.relist().await?;
        self.hydrate_documents().await?;
        if self.env.has_model() {
            self.index(|c| Ok(vectors::recover_uploads(c)?)).await?;
            self.hydrate_vectors().await?;
        }
        Ok(())
    }

    async fn hydrate_documents(&mut self) -> Result<(), Stop> {
        loop {
            let (generation_id, session, items, bytes) = {
                let live = self.live()?;
                (
                    live.generation_id.clone(),
                    live.session.clone(),
                    live.limits.batch_items.clamp(1, MAX_FETCH) as usize,
                    live.limits.batch_bytes.max(1),
                )
            };
            let rows = self
                .index(move |c| store::to_hydrate(c, items, bytes))
                .await?;
            if rows.is_empty() {
                return Ok(());
            }
            let keys: Vec<ArtifactKey> = rows
                .iter()
                .map(|r| ArtifactKey {
                    kind: ArtifactKind::Document,
                    source_kind: wire::MESSAGE.to_owned(),
                    source_id: r.source_id.clone(),
                    content_revision: r.content_rev,
                    component_epoch: r.component_epoch,
                })
                .collect();
            let fetched = self
                .env
                .fetch(generation_id, keys)
                .await
                .map_err(|e| stop_of(&e))?;
            let by_id: HashMap<&str, &table::Artifact> =
                rows.iter().map(|r| (r.source_id.as_str(), r)).collect();
            let mut hydrated = Vec::new();
            let mut rejected = Vec::new();
            let mut gone = Vec::new();
            let mut progressed = false;
            let mut keyless = false;
            for Fetched { item, bytes } in fetched {
                let Some(row) = by_id.get(item.source_id.as_str()) else {
                    continue;
                };
                if item.content_revision != row.content_rev || item.kind != ArtifactKind::Document {
                    continue;
                }
                match (&item.status, bytes, item.extraction_revision) {
                    (FetchStatus::Deferred, _, _) => continue,
                    (FetchStatus::Ready, Some(bytes), Some(rev)) => {
                        progressed = true;
                        let context =
                            document(&row.source_id, row.content_rev, row.component_epoch, rev);
                        match self.env.open(session.clone(), context, bytes).await {
                            Ok(plain) => match artifact::decode(&plain) {
                                Ok(payload) => hydrated.push((
                                    row.source_id.clone(),
                                    row.content_rev,
                                    rev,
                                    payload,
                                )),
                                Err(_) => rejected.push(row.source_id.clone()),
                            },
                            Err(SealError::Unavailable) => {
                                keyless = true;
                                break;
                            }
                            Err(_) => rejected.push(row.source_id.clone()),
                        }
                    }
                    _ => {
                        progressed = true;
                        gone.push(row.source_id.clone());
                    }
                }
            }
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                for id in &rejected {
                    table::mark(&tx, id, state::REJECTED, Some("invalid"))?;
                }
                for id in &gone {
                    table::forget(&tx, id)?;
                }
                for (id, rev, extraction, payload) in &hydrated {
                    if thelemail_store::index::hydrate(&tx, id, payload)? {
                        table::hydrated(&tx, id, *rev, *extraction)?;
                    } else {
                        table::forget(&tx, id)?;
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            if keyless {
                return Err(Stop::Locked);
            }
            if !progressed {
                return Ok(());
            }
        }
    }

    pub async fn hydrate_vectors(&mut self) -> Result<(), Stop> {
        loop {
            let (generation_id, session, items) = {
                let live = self.live()?;
                (
                    live.generation_id.clone(),
                    live.session.clone(),
                    live.limits.batch_items.clamp(1, MAX_FETCH) as usize,
                )
            };
            let found = self
                .index(move |c| {
                    let Some(epoch) = vectors::target(c)? else {
                        return Ok(None);
                    };
                    Ok(Some((epoch, vectors::to_hydrate(c, epoch, items)?)))
                })
                .await?;
            let Some((epoch, rows)) = found.filter(|(_, rows)| !rows.is_empty()) else {
                return Ok(());
            };
            let keys: Vec<ArtifactKey> = rows
                .iter()
                .map(|r| ArtifactKey {
                    kind: ArtifactKind::Vectors,
                    source_kind: wire::MESSAGE.to_owned(),
                    source_id: r.source_id.clone(),
                    content_revision: r.content_rev,
                    component_epoch: epoch,
                })
                .collect();
            let fetched = self
                .env
                .fetch(generation_id, keys)
                .await
                .map_err(|e| stop_of(&e))?;
            let by_id: HashMap<&str, &VectorRow> =
                rows.iter().map(|r| (r.source_id.as_str(), r)).collect();
            let mut opened: Vec<(VectorRow, i64, Vec<u8>)> = Vec::new();
            let mut rejected = Vec::new();
            let mut gone = Vec::new();
            let mut progressed = false;
            let mut keyless = false;
            for Fetched { item, bytes } in fetched {
                let Some(row) = by_id.get(item.source_id.as_str()) else {
                    continue;
                };
                if item.kind != ArtifactKind::Vectors
                    || item.content_revision != row.content_rev
                    || item.component_epoch != epoch
                {
                    continue;
                }
                match (&item.status, bytes, item.extraction_revision) {
                    (FetchStatus::Deferred, _, _) => continue,
                    (FetchStatus::Ready, Some(bytes), Some(rev)) => {
                        progressed = true;
                        let context = vectors_context(&row.source_id, row.content_rev, epoch, rev);
                        match self.env.open(session.clone(), context, bytes).await {
                            Ok(plain) => opened.push(((*row).clone(), rev, plain)),
                            Err(SealError::Unavailable) => {
                                keyless = true;
                                break;
                            }
                            Err(_) => rejected.push(row.source_id.clone()),
                        }
                    }
                    _ => {
                        progressed = true;
                        gone.push(row.source_id.clone());
                    }
                }
            }
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                for id in &rejected {
                    vectors::mark_vectors(&tx, id, epoch, vector_index::REJECTED)?;
                }
                for id in &gone {
                    vectors::drop_vectors(&tx, id, epoch)?;
                }
                for (row, rev, plain) in &opened {
                    let parts = thelemail_search::vectors::local_parts(&tx, row.source)?;
                    let state = match thelemail_search::vectors::usable(plain, epoch, &parts) {
                        Some(passages)
                            if vectors::put(
                                &tx,
                                row.source,
                                row.local_rev,
                                epoch,
                                &passages,
                                Some(*rev),
                            )? =>
                        {
                            vector_index::HYDRATED
                        }
                        Some(_) => continue,
                        None => vector_index::REJECTED,
                    };
                    vectors::mark_vectors(&tx, &row.source_id, epoch, state)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            self.env.vectors_changed();
            if keyless {
                return Err(Stop::Locked);
            }
            if !progressed {
                return Ok(());
            }
        }
    }

    async fn upload_vectors(&mut self) -> Result<(), Stop> {
        loop {
            let (generation_id, session, limits, full) = {
                let live = self.live()?;
                (
                    live.generation_id.clone(),
                    live.session.clone(),
                    live.limits.clone(),
                    live.full,
                )
            };
            if full {
                return Ok(());
            }
            let now = self.env.now();
            let limit = limits.batch_items.clamp(1, 200) as usize;
            let found = self
                .index(move |c| {
                    let Some(epoch) = vectors::target(c)? else {
                        return Ok(None);
                    };
                    let rows: Vec<VectorRow> = vectors::to_upload(c, epoch, limit, now)?
                        .into_iter()
                        .filter(|r| is_uuid(&r.source_id))
                        .collect();
                    vectors::claim_uploads(c, &rows)?;
                    let mut out = Vec::with_capacity(rows.len());
                    for row in rows {
                        let payload = thelemail_search::vectors::read(c, epoch, row.source)?;
                        out.push((row, payload));
                    }
                    Ok(Some((epoch, out)))
                })
                .await?;
            let Some((epoch, rows)) = found.filter(|(_, rows)| !rows.is_empty()) else {
                return Ok(());
            };
            let mut items: Vec<(UploadItem, Vec<u8>)> = Vec::new();
            let mut sent: HashMap<String, i64> = HashMap::new();
            let mut local = Vec::new();
            let mut skipped = Vec::new();
            let mut keyless = false;
            let mut bytes = 0i64;
            for (row, payload) in rows {
                if keyless {
                    skipped.push(row.source);
                    continue;
                }
                let Some(payload) = payload else {
                    local.push(row.source);
                    continue;
                };
                let rev = row.rev + 1;
                let context = vectors_context(&row.source_id, row.content_rev, epoch, rev);
                let sealed = match self
                    .env
                    .seal(
                        session.clone(),
                        context,
                        thelemail_search::vectors::encode(&payload),
                    )
                    .await
                {
                    Ok(sealed) => sealed,
                    Err(SealError::TooLarge | SealError::Invalid) => {
                        local.push(row.source);
                        continue;
                    }
                    Err(SealError::Unavailable) => {
                        keyless = true;
                        skipped.push(row.source);
                        continue;
                    }
                };
                let n = sealed.len() as i64;
                if n > limits.max_artifact_bytes {
                    local.push(row.source);
                    continue;
                }
                if !items.is_empty() && bytes + n > limits.batch_bytes {
                    skipped.push(row.source);
                    continue;
                }
                bytes += n;
                sent.insert(row.source_id.clone(), row.source);
                items.push((
                    UploadItem {
                        kind: ArtifactKind::Vectors,
                        source_kind: wire::MESSAGE.to_owned(),
                        source_id: row.source_id,
                        content_revision: row.content_rev,
                        component_epoch: epoch,
                        extraction_revision: rev,
                        length: n,
                        sha256: hex::encode(Sha256::digest(&sealed)),
                    },
                    sealed,
                ));
            }
            let settled = !local.is_empty();
            self.index(move |c| {
                for source in &local {
                    vectors::settle_upload(c, *source, upload::LOCAL)?;
                }
                for source in &skipped {
                    vectors::defer_upload(c, *source, 0)?;
                }
                Ok(())
            })
            .await?;
            if items.is_empty() {
                if keyless {
                    return Err(Stop::Locked);
                }
                if settled {
                    continue;
                }
                return Ok(());
            }
            let response = match self.env.upload(generation_id, items).await {
                Ok(r) => r,
                Err(err) => {
                    let full = err.code() == Some(&ErrorCode::SearchCapacityExceeded)
                        || err.status() == Some(507);
                    let stop = stop_of(&err);
                    let at = match &stop {
                        Stop::Failed(_) => now + BACKOFF_MAX.as_millis() as i64,
                        _ if full => 0,
                        _ => now + BACKOFF_MIN.as_millis() as i64,
                    };
                    let sources: Vec<i64> = sent.values().copied().collect();
                    self.index(move |c| {
                        for source in &sources {
                            vectors::defer_upload(c, *source, at)?;
                        }
                        Ok(())
                    })
                    .await?;
                    if full {
                        if let Some(live) = self.live.as_mut() {
                            live.full = true;
                        }
                        return Ok(());
                    }
                    if matches!(stop, Stop::Failed(_)) {
                        return Ok(());
                    }
                    return Err(stop);
                }
            };
            let retry_at = now + BACKOFF_MIN.as_millis() as i64;
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                let mut waiting = sent;
                for r in response
                    .results
                    .iter()
                    .filter(|r| r.kind == ArtifactKind::Vectors)
                {
                    let Some(source) = waiting.remove(&r.source_id) else {
                        continue;
                    };
                    match r.status {
                        UploadStatus::Stored | UploadStatus::Exists => {
                            vectors::uploaded(&tx, source, r.extraction_revision)?
                        }
                        _ => vectors::settle_upload(&tx, source, upload::CLEAN)?,
                    }
                }
                for source in waiting.values() {
                    vectors::defer_upload(&tx, *source, retry_at)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
            if keyless {
                return Err(Stop::Locked);
            }
        }
    }

    async fn flush(&mut self) -> Result<(), Stop> {
        let generation_id = self.live()?.generation_id.clone();
        let now = self.env.now();
        let model = self.env.has_model();
        let settled = self
            .index(move |c| {
                table::expire(c, now)?;
                let mut out = Vec::new();
                for h in table::held(c)? {
                    let s = if h.kind == claim::VECTORS && !model {
                        Settlement::Released
                    } else {
                        store::settlement(c, &h)?
                    };
                    out.push((h, s));
                }
                Ok(out)
            })
            .await?;
        let progress = settled
            .iter()
            .any(|(_, s)| matches!(s, Settlement::Done | Settlement::Failed(_)));
        let mut refused = settled
            .iter()
            .any(|(_, s)| matches!(s, Settlement::Released));
        let mut done = Vec::new();
        let mut reports: HashMap<String, Vec<(Held, ClaimReport)>> = HashMap::new();
        let mut bodies = Vec::new();
        for (h, s) in settled {
            match s {
                Settlement::Done if h.kind == claim::OCR => {
                    let r = report(&h, Outcome::Done, None);
                    reports.entry(h.claim_id.clone()).or_default().push((h, r));
                }
                Settlement::Done => done.push(h),
                Settlement::Released => {
                    let r = report(&h, Outcome::Released, None);
                    reports.entry(h.claim_id.clone()).or_default().push((h, r));
                }
                Settlement::Failed(reason) => {
                    let r = report(&h, Outcome::Failed, Some(reason));
                    reports.entry(h.claim_id.clone()).or_default().push((h, r));
                }
                Settlement::NeedsBody => bodies.push(h),
                Settlement::Uploading => {}
            }
        }
        for h in bodies {
            if self.env.fetch_body(h.source_id.clone()).await.is_ok() {
                continue;
            }
            let tries = self.body_tries.entry(h.source_id.clone()).or_default();
            *tries += 1;
            if *tries >= BODY_ATTEMPTS {
                self.body_tries.remove(&h.source_id);
                let r = if h.kind == claim::OCR {
                    refused = true;
                    report(&h, Outcome::Released, None)
                } else {
                    report(&h, Outcome::Failed, Some("body".to_owned()))
                };
                reports.entry(h.claim_id.clone()).or_default().push((h, r));
            }
        }
        for (claim_id, list) in reports {
            let items: Vec<ClaimReport> = list.iter().map(|(_, r)| r.clone()).collect();
            self.env
                .release(generation_id.clone(), claim_id, items)
                .await
                .map_err(|e| stop_of(&e))?;
            done.extend(list.into_iter().map(|(h, _)| h));
        }
        if !done.is_empty() {
            self.index(move |c| Ok(table::release_held(c, &done)?))
                .await?;
        }
        if progress {
            self.claim_at = 0;
            self.claim_pause = BACKOFF_MIN;
        } else if refused {
            self.claim_at = now + self.claim_pause.as_millis() as i64;
            self.claim_pause = (self.claim_pause * 2).min(BACKOFF_MAX);
        }
        Ok(())
    }

    async fn renew(&mut self) -> Result<(), Stop> {
        let generation_id = self.live()?.generation_id.clone();
        let now = self.env.now();
        let held = self.index(|c| Ok(table::held(c)?)).await?;
        let due: HashSet<String> = held
            .iter()
            .filter(|h| h.expires_at - now < RENEW_BEFORE)
            .map(|h| h.claim_id.clone())
            .collect();
        for claim_id in due {
            let r = self
                .env
                .renew(generation_id.clone(), claim_id.clone())
                .await
                .map_err(|e| stop_of(&e))?;
            let at = millis(&r.expires_at);
            self.index(move |c| {
                match at {
                    Some(at) if r.renewed > 0 => table::extend(c, &claim_id, at)?,
                    _ => table::drop_claim(c, &claim_id)?,
                }
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    async fn sync_failed(&mut self) -> Result<(), Stop> {
        let generation_id = self.live()?.generation_id.clone();
        let mut after: Option<String> = None;
        let mut failures = Vec::new();
        loop {
            let page = self
                .env
                .failed(generation_id.clone(), after.clone())
                .await
                .map_err(|e| stop_of(&e))?;
            failures.extend(page.items.into_iter().filter(|f| {
                f.source_kind == wire::MESSAGE
                    && f.kind != ArtifactKind::Ocr
                    && is_uuid(&f.source_id)
            }));
            match page.next {
                Some(next) if Some(&next) != after.as_ref() => after = Some(next),
                _ => break,
            }
        }
        self.failed_at = self.env.now();
        if failures.is_empty() {
            return Ok(());
        }
        self.index(move |c| {
            let tx = c.unchecked_transaction()?;
            for f in &failures {
                let reason = store::reason_code(Some(&f.reason), "failed");
                match f.kind {
                    ArtifactKind::Vectors => {
                        vectors::fail_vectors(&tx, &f.source_id, f.content_revision, &reason)?
                    }
                    _ => {
                        store::fail(&tx, &f.source_id, f.content_revision, &reason)?;
                    }
                }
            }
            tx.commit()?;
            Ok(())
        })
        .await?;
        Ok(())
    }

    pub async fn upload(&mut self) -> Result<(), Stop> {
        loop {
            let (generation_id, session, limits, full) = {
                let live = self.live()?;
                (
                    live.generation_id.clone(),
                    live.session.clone(),
                    live.limits.clone(),
                    live.full,
                )
            };
            if full {
                return Ok(());
            }
            let now = self.env.now();
            let limit = limits.batch_items.clamp(1, 200) as usize;
            let rows = self
                .index(move |c| {
                    let rows = table::due(c, now, limit)?;
                    let mut out = Vec::new();
                    for row in rows {
                        let doc = artifact::read(c, &row.source_id)?;
                        out.push((row, doc));
                    }
                    Ok(out)
                })
                .await?;
            if rows.is_empty() {
                return Ok(());
            }
            let mut items: Vec<(UploadItem, Vec<u8>)> = Vec::new();
            let mut local = Vec::new();
            let mut dropped = Vec::new();
            let mut deferred = Vec::new();
            let mut bytes = 0i64;
            for (row, doc) in rows {
                let Some(doc) =
                    doc.filter(|d| d.body == thelemail_search::types::coverage::COMPLETE)
                else {
                    dropped.push(row.source_id);
                    continue;
                };
                let rev = row.extraction_rev + 1;
                let context = document(&row.source_id, row.content_rev, DOCUMENT_EPOCH, rev);
                let sealed = match self
                    .env
                    .seal(session.clone(), context, artifact::encode(&doc))
                    .await
                {
                    Ok(sealed) => sealed,
                    Err(SealError::TooLarge | SealError::Invalid) => {
                        local.push(row.source_id);
                        continue;
                    }
                    Err(SealError::Unavailable) => return Err(Stop::Locked),
                };
                let n = sealed.len() as i64;
                if n > limits.max_artifact_bytes {
                    local.push(row.source_id);
                    continue;
                }
                if !items.is_empty() && bytes + n > limits.batch_bytes {
                    deferred.push(row.source_id);
                    continue;
                }
                bytes += n;
                items.push((
                    UploadItem {
                        kind: ArtifactKind::Document,
                        source_kind: wire::MESSAGE.to_owned(),
                        source_id: row.source_id,
                        content_revision: row.content_rev,
                        component_epoch: DOCUMENT_EPOCH,
                        extraction_revision: rev,
                        length: n,
                        sha256: hex::encode(Sha256::digest(&sealed)),
                    },
                    sealed,
                ));
            }
            let skipped = !local.is_empty() || !dropped.is_empty();
            self.index(move |c| {
                for id in &local {
                    table::mark(c, id, state::LOCAL, Some("tooLarge"))?;
                }
                for id in &dropped {
                    table::forget(c, id)?;
                }
                Ok(())
            })
            .await?;
            if items.is_empty() {
                if skipped {
                    continue;
                }
                return Ok(());
            }
            let sent: Vec<(String, i64)> = items
                .iter()
                .map(|(i, _)| (i.source_id.clone(), i.content_revision))
                .collect();
            let response = match self.env.upload(generation_id, items).await {
                Ok(r) => r,
                Err(err) => {
                    if err.code() == Some(&ErrorCode::SearchCapacityExceeded)
                        || err.status() == Some(507)
                    {
                        if let Some(live) = self.live.as_mut() {
                            live.full = true;
                        }
                        return Ok(());
                    }
                    let stop = stop_of(&err);
                    if matches!(stop, Stop::Failed(_)) {
                        let at = now + BACKOFF_MAX.as_millis() as i64;
                        self.index(move |c| {
                            for (id, _) in &sent {
                                table::defer(c, id, at)?;
                            }
                            Ok(())
                        })
                        .await?;
                        return Ok(());
                    }
                    return Err(stop);
                }
            };
            let answered: HashSet<String> = response
                .results
                .iter()
                .map(|r| r.source_id.clone())
                .collect();
            let retry_at = now + BACKOFF_MIN.as_millis() as i64;
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                for r in &response.results {
                    match r.status {
                        UploadStatus::Stored | UploadStatus::Exists => table::uploaded(
                            &tx,
                            &r.source_id,
                            r.content_revision,
                            r.extraction_revision,
                            r.seq,
                        )?,
                        UploadStatus::StaleRevision => table::forget(&tx, &r.source_id)?,
                        UploadStatus::Inaccessible => {
                            table::mark(&tx, &r.source_id, state::LOCAL, Some("inaccessible"))?
                        }
                        _ => table::uploaded(
                            &tx,
                            &r.source_id,
                            r.content_revision,
                            r.extraction_revision,
                            None,
                        )?,
                    }
                }
                for (id, _) in sent.iter().filter(|(id, _)| !answered.contains(id)) {
                    table::defer(&tx, id, retry_at)?;
                }
                for id in &deferred {
                    table::defer(&tx, id, 0)?;
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        }
    }

    pub async fn publish(&mut self) -> Result<bool, Stop> {
        if self.live()?.full {
            return Ok(false);
        }
        let ids = self
            .index(|c| store::candidates(c, DESCRIPTOR_BATCH))
            .await?;
        if ids.is_empty() {
            self.upload().await?;
            if self.env.has_model() {
                self.upload_vectors().await?;
            }
            return Ok(false);
        }
        self.relist().await?;
        let ids = self
            .index(move |c| {
                let still: HashSet<String> = store::candidates(c, DESCRIPTOR_BATCH * 4)?
                    .into_iter()
                    .collect();
                Ok(ids
                    .into_iter()
                    .filter(|id| still.contains(id))
                    .collect::<Vec<_>>())
            })
            .await?;
        let ids: Vec<String> = ids.into_iter().filter(|id| is_uuid(id)).collect();
        let mut moved = false;
        if !ids.is_empty() {
            let found = self.env.descriptors(ids).await.map_err(|e| stop_of(&e))?;
            moved = !found.results.is_empty();
            self.index(move |c| {
                let tx = c.unchecked_transaction()?;
                for r in &found.results {
                    let rev = r.descriptor.as_ref().map(|d| d.content_revision);
                    match (&r.status, rev) {
                        (DescriptorStatus::Ready | DescriptorStatus::NewerRevision, Some(rev)) => {
                            table::set(&tx, &r.source_id, rev, state::DUE, None)?
                        }
                        (status, rev) => table::set(
                            &tx,
                            &r.source_id,
                            rev.unwrap_or(0),
                            state::LOCAL,
                            Some(status.as_str()),
                        )?,
                    }
                }
                tx.commit()?;
                Ok(())
            })
            .await?;
        }
        self.upload().await?;
        if self.env.has_model() {
            self.upload_vectors().await?;
        }
        Ok(moved)
    }

    pub async fn round(&mut self) -> Result<Round, Stop> {
        let now = self.env.now();
        let waiting = self.index(store::waiting).await?;
        let model = self.env.has_model();
        let vectors_waiting = model
            && self
                .index(|c| {
                    Ok(match vectors::target(c)? {
                        Some(epoch) => vectors::unhydrated(c, epoch)? > 0,
                        None => false,
                    })
                })
                .await?;
        if (waiting > 0 || vectors_waiting) && now - self.relisted_at >= RELIST_EVERY {
            self.hydrate().await?;
        }
        self.flush().await?;
        let published = self.publish().await?;
        self.renew().await?;
        if self.env.now() - self.failed_at >= FAILED_EVERY {
            self.sync_failed().await?;
        }
        let held = self.index(|c| Ok(table::held(c)?.len())).await?;
        if held > 0 {
            return Ok(Round::Holding);
        }
        if published {
            return Ok(Round::Busy);
        }
        if self.env.now() < self.claim_at {
            return Ok(Round::Idle);
        }
        let generation_id = self.live()?.generation_id.clone();
        let mut kinds = vec![ArtifactKind::Document];
        if self.env.has_model() {
            kinds.push(ArtifactKind::Vectors);
        }
        if self.env.ocr() {
            kinds.push(ArtifactKind::Ocr);
        }
        let limit = if kinds.contains(&ArtifactKind::Vectors) {
            VECTOR_BATCH
        } else {
            DOCUMENT_BATCH
        };
        let batch = self
            .env
            .claim(generation_id, kinds, limit)
            .await
            .map_err(|e| stop_of(&e))?;
        let Some(at) = millis(&batch.expires_at) else {
            return Ok(Round::Idle);
        };
        let items: Vec<(i64, String, i64)> = batch
            .items
            .iter()
            .filter(|i| i.source_kind == wire::MESSAGE && is_uuid(&i.source_id))
            .filter_map(|i| {
                let kind = match i.kind {
                    ArtifactKind::Vectors => claim::VECTORS,
                    ArtifactKind::Ocr => claim::OCR,
                    ArtifactKind::Document => claim::DOCUMENT,
                    ArtifactKind::Other(_) => return None,
                };
                Some((kind, i.source_id.clone(), i.content_revision))
            })
            .collect();
        if items.is_empty() {
            return Ok(Round::Idle);
        }
        let items_have_vectors = items.iter().any(|(k, _, _)| *k == claim::VECTORS);
        let items_have_ocr = items.iter().any(|(k, _, _)| *k == claim::OCR);
        let claim_id = batch.claim_id;
        self.index(move |c| {
            table::hold(c, &claim_id, at, &items)?;
            if items_have_ocr {
                thelemail_search::attachments::ocr_backfill(c)?;
            }
            for (kind, source_id, content_rev) in &items {
                if *kind == claim::VECTORS {
                    vectors::hold_upload(c, source_id, *content_rev)?;
                }
                if *kind == claim::OCR {
                    thelemail_search::attachments::wake_ocr(c, source_id)?;
                }
            }
            Ok(())
        })
        .await?;
        if items_have_vectors {
            self.env.vectors_changed();
        }
        if items_have_ocr {
            self.env.ocr_changed();
        }
        Ok(Round::Busy)
    }

    pub async fn release_all(&mut self) {
        let Some(generation_id) = self.generation().map(str::to_owned) else {
            return;
        };
        let Ok(held) = self.index(|c| Ok(table::held(c)?)).await else {
            return;
        };
        release_rows(self.env.as_ref(), &generation_id, held).await;
        let _ = self.index(|c| Ok(table::clear_held(c)?)).await;
    }
}

async fn release_rows<E: Env>(env: &E, generation_id: &str, held: Vec<Held>) {
    let mut by_claim: HashMap<String, Vec<ClaimReport>> = HashMap::new();
    for h in &held {
        by_claim
            .entry(h.claim_id.clone())
            .or_default()
            .push(report(h, Outcome::Released, None));
    }
    for (claim_id, items) in by_claim {
        if let Err(err) = env.release(generation_id.to_owned(), claim_id, items).await {
            tracing::debug!("search: releasing claims failed: {err}");
        }
    }
}

pub async fn run<E: Env>(
    engine: Arc<tokio::sync::Mutex<Engine<E>>>,
    env: Arc<E>,
    cancel: CancellationToken,
    first: watch::Sender<bool>,
    wake: Arc<tokio::sync::Notify>,
) {
    let mut backoff = BACKOFF_MIN;
    'outer: loop {
        if cancel.is_cancelled() {
            return;
        }
        let resolved = {
            let mut e = engine.lock().await;
            e.resolve().await
        };
        let attached = env.attach().await;
        let stop = match resolved {
            Ok(()) if attached => {
                let hydrated = {
                    let mut e = engine.lock().await;
                    e.hydrate().await
                };
                match hydrated {
                    Ok(()) => {
                        let _ = first.send(true);
                        env.settled().await;
                        backoff = BACKOFF_MIN;
                        loop {
                            let round = {
                                let mut e = engine.lock().await;
                                e.round().await
                            };
                            match round {
                                Ok(Round::Busy) => {
                                    if cancel.is_cancelled() {
                                        return;
                                    }
                                }
                                Ok(Round::Holding) => {
                                    tokio::select! {
                                        _ = cancel.cancelled() => return,
                                        _ = tokio::time::sleep(HOLDING) => {}
                                    }
                                }
                                Ok(Round::Idle) => {
                                    tokio::select! {
                                        _ = cancel.cancelled() => return,
                                        _ = wake.notified() => {}
                                        _ = tokio::time::sleep(IDLE) => {}
                                    }
                                }
                                Err(stop) => break stop,
                            }
                        }
                    }
                    Err(stop) => stop,
                }
            }
            Ok(_) => Stop::Failed("the index did not attach".to_owned()),
            Err(stop) => stop,
        };
        let _ = first.send(true);
        match stop {
            Stop::Regenerate => {
                engine.lock().await.forget();
                continue 'outer;
            }
            Stop::Locked => {
                engine.lock().await.release_all().await;
                cancel.cancel();
                return;
            }
            Stop::Offline | Stop::Failed(_) => {
                if let Stop::Failed(reason) = &stop {
                    tracing::warn!("search: sharing paused: {reason}");
                }
                engine.lock().await.forget();
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}

pub struct CoreEnv {
    core: Arc<Core>,
    account_id: String,
}

fn root_error(err: &thelemail_keystore::SearchError) -> RootError {
    match err.refusal() {
        Some(SearchRefusal::Locked | SearchRefusal::NoSession) => RootError::Locked,
        Some(SearchRefusal::StaleEpoch) => RootError::Stale,
        Some(SearchRefusal::Invalid) => RootError::Invalid,
        _ => RootError::Failed,
    }
}

fn seal_error(err: &thelemail_keystore::SearchError) -> SealError {
    match err.refusal() {
        Some(SearchRefusal::TooLarge) => SealError::TooLarge,
        Some(SearchRefusal::Invalid) => SealError::Invalid,
        _ => SealError::Unavailable,
    }
}

impl Env for CoreEnv {
    type Session = thelemail_keystore::SearchSession;

    async fn state(&self) -> Result<SyncState, ApiError> {
        wire::state(self.core.api(), &self.account_id).await
    }

    async fn enable(&self) -> Result<SyncState, ApiError> {
        wire::enable(self.core.api(), &self.account_id).await
    }

    async fn register(&self, generation: NewGeneration) -> Result<Registered, ApiError> {
        wire::register(self.core.api(), &self.account_id, &generation).await
    }

    async fn list(
        &self,
        generation_id: String,
        after_seq: i64,
        limit: i64,
    ) -> Result<ArtifactPage, ApiError> {
        wire::list(
            self.core.api(),
            &self.account_id,
            &generation_id,
            after_seq,
            limit,
        )
        .await
    }

    async fn fetch(
        &self,
        generation_id: String,
        keys: Vec<ArtifactKey>,
    ) -> Result<Vec<Fetched>, ApiError> {
        wire::fetch(self.core.api(), &self.account_id, &generation_id, &keys).await
    }

    async fn upload(
        &self,
        generation_id: String,
        items: Vec<(UploadItem, Vec<u8>)>,
    ) -> Result<UploadResponse, ApiError> {
        wire::upload(self.core.api(), &self.account_id, &generation_id, &items).await
    }

    async fn claim(
        &self,
        generation_id: String,
        kinds: Vec<ArtifactKind>,
        limit: i64,
    ) -> Result<ClaimBatch, ApiError> {
        let request = wire::ClaimRequest {
            generation_id: &generation_id,
            kinds: &kinds,
            device_class: wire::DESKTOP,
            limit,
        };
        wire::claim(self.core.api(), &self.account_id, &request).await
    }

    async fn renew(&self, generation_id: String, claim_id: String) -> Result<Renewal, ApiError> {
        wire::renew(self.core.api(), &self.account_id, &generation_id, &claim_id).await
    }

    async fn release(
        &self,
        generation_id: String,
        claim_id: String,
        items: Vec<ClaimReport>,
    ) -> Result<(), ApiError> {
        wire::release(
            self.core.api(),
            &self.account_id,
            &generation_id,
            &claim_id,
            &items,
        )
        .await
    }

    async fn failed(
        &self,
        generation_id: String,
        after: Option<String>,
    ) -> Result<FailurePage, ApiError> {
        wire::failed(
            self.core.api(),
            &self.account_id,
            &generation_id,
            after.as_deref(),
        )
        .await
    }

    async fn descriptors(&self, ids: Vec<String>) -> Result<DescriptorResponse, ApiError> {
        wire::descriptors(self.core.api(), &self.account_id, &ids).await
    }

    fn open_root(
        &self,
        bundle: Option<Vec<u8>>,
    ) -> impl Future<Output = Result<Opened<Self::Session>, RootError>> + Send {
        let (core, account_id) = (self.core.clone(), self.account_id.clone());
        async move {
            tokio::task::spawn_blocking(move || {
                core.keystore()
                    .open_search_root(&account_id, bundle.as_deref())
                    .map(|o| Opened {
                        generation_id: o.session.generation_id().to_owned(),
                        session: o.session,
                        bundle: o.minted_bundle,
                    })
                    .map_err(|e| root_error(&e))
            })
            .await
            .unwrap_or(Err(RootError::Failed))
        }
    }

    fn record(&self) -> Option<(String, Vec<u8>)> {
        crate::search_index::record(&self.account_id)
    }

    fn adopt(&self, generation_id: &str, bundle: &[u8]) -> impl Future<Output = bool> + Send {
        let (core, account_id) = (self.core.clone(), self.account_id.clone());
        let (generation_id, bundle) = (generation_id.to_owned(), bundle.to_vec());
        async move {
            tokio::task::spawn_blocking(move || {
                crate::search_index::adopt(&core, &account_id, &generation_id, &bundle).is_ok()
            })
            .await
            .unwrap_or(false)
        }
    }

    fn attach(&self) -> impl Future<Output = bool> + Send {
        let (core, account_id) = (self.core.clone(), self.account_id.clone());
        async move {
            tokio::task::spawn_blocking(move || {
                match crate::search_index::ensure(&core, &account_id) {
                    Ok(()) => true,
                    Err(err) => {
                        tracing::warn!("search: search index not open: {err:?}");
                        false
                    }
                }
            })
            .await
            .unwrap_or(false)
        }
    }

    fn settled(&self) -> impl Future<Output = ()> + Send {
        let (core, account_id) = (self.core.clone(), self.account_id.clone());
        async move {
            let _ =
                tokio::task::spawn_blocking(move || crate::search_index::prune(&core, &account_id))
                    .await;
        }
    }

    async fn seal(
        &self,
        session: Arc<Self::Session>,
        context: ArtifactContext,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, SealError> {
        tokio::task::spawn_blocking(move || {
            session
                .seal_artifact(&context, &payload)
                .map_err(|e| seal_error(&e))
        })
        .await
        .unwrap_or(Err(SealError::Unavailable))
    }

    async fn open(
        &self,
        session: Arc<Self::Session>,
        context: ArtifactContext,
        artifact: Vec<u8>,
    ) -> Result<Vec<u8>, SealError> {
        tokio::task::spawn_blocking(move || {
            session
                .open_artifact(&context, &artifact)
                .map(|p| p.to_vec())
                .map_err(|e| seal_error(&e))
        })
        .await
        .unwrap_or(Err(SealError::Unavailable))
    }

    fn index<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> impl Future<Output = Result<T, String>> + Send {
        let (core, account_id) = (self.core.clone(), self.account_id.clone());
        async move {
            tokio::task::spawn_blocking(move || {
                core.mirror().with_conn(&account_id, |conn| {
                    if !thelemail_store::search_db::is_attached(conn) {
                        return Err("detached".to_owned());
                    }
                    f(conn).map_err(|e| e.to_string())
                })
            })
            .await
            .map_err(|e| e.to_string())?
        }
    }

    async fn fetch_body(&self, id: String) -> Result<(), String> {
        crate::mirror::fetch_body(&self.core, &self.account_id, &id, None).await
    }

    fn now(&self) -> i64 {
        jiff::Timestamp::now().as_millisecond()
    }

    fn has_model(&self) -> bool {
        crate::semantic::available(&self.core)
    }

    fn vectors_changed(&self) {
        crate::semantic::kick(&self.core, &self.account_id);
    }

    fn ocr(&self) -> bool {
        crate::ocr_text::enabled(&self.core)
    }

    fn ocr_changed(&self) {
        crate::ocr_text::kick(&self.core, &self.account_id);
    }
}

pub struct Handle {
    cancel: CancellationToken,
    wake: Arc<tokio::sync::Notify>,
    env: Arc<CoreEnv>,
    engine: Arc<tokio::sync::Mutex<Engine<CoreEnv>>>,
    current: Arc<Mutex<Option<String>>>,
    first: watch::Receiver<bool>,
}

#[derive(Default)]
pub struct Shares {
    running: Mutex<HashMap<String, Arc<Handle>>>,
    runtime: Mutex<Option<tokio::runtime::Handle>>,
}

impl Shares {
    fn get(&self, account_id: &str) -> Option<Arc<Handle>> {
        self.running
            .lock()
            .expect("search shares")
            .get(account_id)
            .cloned()
    }

    fn take(&self, account_id: &str) -> Option<Arc<Handle>> {
        self.running
            .lock()
            .expect("search shares")
            .remove(account_id)
    }

    fn ids(&self) -> Vec<String> {
        self.running
            .lock()
            .expect("search shares")
            .keys()
            .cloned()
            .collect()
    }
}

pub fn start(core: &Arc<Core>, account_id: &str) -> watch::Receiver<bool> {
    let shares = core.search().shares();
    if let Some(running) = shares.get(account_id)
        && !running.cancel.is_cancelled()
    {
        return running.first.clone();
    }
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        *shares.runtime.lock().expect("search runtime") = Some(rt);
    }
    let env = Arc::new(CoreEnv {
        core: core.clone(),
        account_id: account_id.to_owned(),
    });
    let engine = Engine::new(env.clone());
    let current = engine.current.clone();
    let engine = Arc::new(tokio::sync::Mutex::new(engine));
    let (tx, rx) = watch::channel(false);
    let wake = Arc::new(tokio::sync::Notify::new());
    let handle = Arc::new(Handle {
        cancel: CancellationToken::new(),
        wake: wake.clone(),
        env: env.clone(),
        engine: engine.clone(),
        current,
        first: rx.clone(),
    });
    shares
        .running
        .lock()
        .expect("search shares")
        .insert(account_id.to_owned(), handle.clone());
    tokio::spawn(run(engine, env, handle.cancel.clone(), tx, wake));
    rx
}

pub fn sharing(core: &Core, account_id: &str) -> bool {
    core.search().shares().get(account_id).is_some_and(|h| {
        !h.cancel.is_cancelled() && h.current.lock().expect("search generation").is_some()
    })
}

pub fn nudge(core: &Core, account_id: &str) {
    if let Some(handle) = core.search().shares().get(account_id) {
        handle.wake.notify_one();
    }
}

pub async fn listed(core: &Core, account_id: &str) {
    let Some(handle) = core.search().shares().get(account_id) else {
        return;
    };
    let mut first = handle.first.clone();
    let _ = tokio::time::timeout(FIRST_WAIT, first.wait_for(|done| *done)).await;
}

pub async fn hydrated(mut first: watch::Receiver<bool>) {
    let _ = first.wait_for(|done| *done).await;
}

pub async fn barrier(core: &Core, account_id: &str) {
    let Some(handle) = core.search().shares().get(account_id) else {
        return;
    };
    let mut first = handle.first.clone();
    if tokio::time::timeout(FIRST_WAIT, first.wait_for(|done| *done))
        .await
        .is_err()
    {
        return;
    }
    let mut engine = handle.engine.lock().await;
    if engine.generation().is_none() {
        return;
    }
    if let Err(stop) = engine.hydrate().await {
        tracing::debug!("search: hydrating before the body sync stopped: {stop:?}");
    }
}

pub async fn stop(core: &Core, account_id: &str) {
    crate::semantic::stop(core, account_id);
    let Some(handle) = core.search().shares().take(account_id) else {
        return;
    };
    handle.cancel.cancel();
    let generation = handle.current.lock().expect("search generation").clone();
    let held = held_now(core, account_id);
    if let Some(generation_id) = generation
        && !held.is_empty()
    {
        let _ = tokio::time::timeout(
            RELEASE_GRACE,
            release_rows(handle.env.as_ref(), &generation_id, held),
        )
        .await;
    }
}

fn held_now(core: &Core, account_id: &str) -> Vec<Held> {
    core.mirror()
        .with_conn(account_id, |conn| {
            if !thelemail_store::search_db::is_attached(conn) {
                return Ok(Vec::new());
            }
            let held = table::held(conn).map_err(|e| e.to_string())?;
            table::clear_held(conn).map_err(|e| e.to_string())?;
            Ok(held)
        })
        .unwrap_or_default()
}

pub fn halt(core: &Core, account_id: &str) {
    crate::semantic::stop(core, account_id);
    let shares = core.search().shares();
    let Some(handle) = shares.take(account_id) else {
        return;
    };
    handle.cancel.cancel();
    let generation = handle.current.lock().expect("search generation").clone();
    let held = held_now(core, account_id);
    let (Some(generation_id), false) = (generation, held.is_empty()) else {
        return;
    };
    let env = handle.env.clone();
    let release = async move {
        let _ = tokio::time::timeout(
            RELEASE_GRACE,
            release_rows(env.as_ref(), &generation_id, held),
        )
        .await;
    };
    match tokio::runtime::Handle::try_current() {
        Ok(rt) => {
            rt.spawn(release);
        }
        Err(_) => {
            let rt = shares.runtime.lock().expect("search runtime").clone();
            if let Some(rt) = rt {
                rt.block_on(release);
            }
        }
    }
}

pub fn halt_all(core: &Core) {
    crate::semantic::stop_all(core);
    for id in core.search().shares().ids() {
        halt(core, &id);
    }
}

#[cfg(test)]
mod tests;
