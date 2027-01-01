use std::collections::{BTreeMap, VecDeque};

use rusqlite::params;

use super::*;
use crate::api::ErrorBody;
use crate::api::search_sync::{
    ClaimFailure, ClaimItem, Descriptor, DescriptorResult, FetchItem, Generation, Limits,
    UploadResult,
};

const ACCOUNT: &str = "11111111-2222-4333-8444-555555555555";
const LOCAL: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const SERVER: &str = "aaaaaaaa-0000-4000-8000-000000000002";
const M1: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const M2: &str = "bbbbbbbb-0000-4000-8000-000000000002";
const M3: &str = "bbbbbbbb-0000-4000-8000-000000000003";
const NOW: i64 = 1_800_000_000_000;

fn mime(word: &str) -> String {
    format!(
        "From: Mara Calloway <mara@thelemail.test>\r\n\
To: Ivo Calloway <ivo@thelemail.test>\r\n\
Subject: Harbour survey\r\n\
Content-Type: text/plain\r\n\
\r\n\
The {word} opens at dawn.\r\n"
    )
}

fn scan_mime(word: &str) -> String {
    format!(
        "From: Mara Calloway <mara@thelemail.test>\r\n\
To: Ivo Calloway <ivo@thelemail.test>\r\n\
Subject: Harbour survey\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain\r\n\
\r\n\
The {word} opens at dawn.\r\n\
--b\r\n\
Content-Type: image/png; name=\"invoice.png\"\r\n\
Content-Disposition: attachment; filename=\"invoice.png\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGP4DwABAQEAWk1v8QAAAABJRU5ErkJggg==\r\n\
--b--\r\n"
    )
}

fn ocr_claim(id: &str, items: &[(&str, i64)], expires: i64) -> ClaimBatch {
    let mut batch = claim(id, items, expires);
    for item in &mut batch.items {
        item.kind = ArtifactKind::Ocr;
    }
    batch
}

fn bundle(generation_id: &str, epoch: i64) -> Vec<u8> {
    format!(r#"{{"bundleId":"{generation_id}","productKeyEpoch":{epoch}}}"#).into_bytes()
}

fn limits() -> Limits {
    Limits {
        max_bytes: 1 << 30,
        max_objects: 100_000,
        batch_items: 100,
        batch_bytes: 8 << 20,
        min_artifact_bytes: 0,
        max_artifact_bytes: 8 << 20,
        page_size: 2,
    }
}

fn conflict(code: ErrorCode) -> ApiError {
    ApiError::Conflict(Some(ErrorBody {
        code,
        message: String::new(),
        request_id: None,
        retry_after_seconds: None,
    }))
}

fn sealed(context: &ArtifactContext, payload: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "{}|{}|{}|{}|",
        context.source_id,
        context.content_revision,
        context.component_epoch,
        context.extraction_revision
    )
    .into_bytes();
    out.extend_from_slice(payload);
    out
}

#[derive(Clone)]
struct Stored {
    content_rev: i64,
    extraction_rev: i64,
    seq: i64,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Server {
    enabled: bool,
    generation: Option<String>,
    min_epoch: i64,
    artifacts: BTreeMap<String, Stored>,
    vectors: BTreeMap<String, Stored>,
    seq: i64,
    claims: VecDeque<ClaimBatch>,
    offered: Vec<(String, i64)>,
    taken: Vec<String>,
    renewed: i64,
    failures: Vec<ClaimFailure>,
    revisions: HashMap<String, i64>,
    calls: Vec<String>,
    uploads: Vec<UploadItem>,
    releases: Vec<(String, ClaimReport)>,
    down: bool,
    race: Option<String>,
}

struct Fake {
    server: Mutex<Server>,
    record: Mutex<Option<(String, Vec<u8>)>>,
    conn: Mutex<Connection>,
    bodies: Mutex<HashMap<String, String>>,
    fetched: Mutex<Vec<String>>,
    clock: Mutex<i64>,
    ticking: Mutex<Option<tokio::time::Instant>>,
    model: std::sync::atomic::AtomicBool,
    changed: std::sync::atomic::AtomicUsize,
    ocr: std::sync::atomic::AtomicBool,
    ocr_kicks: std::sync::atomic::AtomicUsize,
    _dir: tempfile::TempDir,
}

impl Fake {
    fn new() -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        let conn = thelemail_store::db::open_account_db(
            &dir.path().join("offline.db"),
            &thelemail_store::db::generate_db_key(),
            ACCOUNT,
        )
        .unwrap();
        let path = thelemail_store::search_db::search_db_path(dir.path(), ACCOUNT, LOCAL).unwrap();
        thelemail_store::search_db::attach(&conn, &path, &[7; 32]).unwrap();
        Arc::new(Self {
            server: Mutex::new(Server {
                enabled: true,
                min_epoch: 1,
                ..Server::default()
            }),
            record: Mutex::new(Some((LOCAL.to_owned(), bundle(LOCAL, 1)))),
            conn: Mutex::new(conn),
            bodies: Mutex::default(),
            fetched: Mutex::default(),
            clock: Mutex::new(NOW),
            ticking: Mutex::default(),
            model: std::sync::atomic::AtomicBool::new(false),
            changed: std::sync::atomic::AtomicUsize::new(0),
            ocr: std::sync::atomic::AtomicBool::new(false),
            ocr_kicks: std::sync::atomic::AtomicUsize::new(0),
            _dir: dir,
        })
    }

    fn server(&self) -> std::sync::MutexGuard<'_, Server> {
        self.server.lock().unwrap()
    }

    fn calls(&self) -> Vec<String> {
        self.server().calls.clone()
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        f(&self.conn.lock().unwrap())
    }

    fn message(&self, id: &str, at: &str) {
        self.with(|c| {
            c.execute(
                "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
                 sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox',?2,'Harbour survey','Mara Calloway','mara@thelemail.test','','t','ok')",
                params![id, at],
            )
            .unwrap();
            thelemail_store::index::refresh(c, id).unwrap();
        });
    }

    fn store_body(conn: &Connection, id: &str, mime: &str) {
        conn.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             SELECT rowid, ?2, '', ?3, 't' FROM messages WHERE id = ?1",
            params![id, mime.as_bytes(), mime.len() as i64],
        )
        .unwrap();
        thelemail_store::index::refresh(conn, id).unwrap();
    }

    fn body(&self, id: &str, word: &str) {
        self.with(|c| Self::store_body(c, id, &mime(word)));
    }

    fn remote_body(&self, id: &str, word: &str) {
        self.bodies
            .lock()
            .unwrap()
            .insert(id.to_owned(), mime(word));
    }

    fn hits(&self, word: &str) -> i64 {
        self.with(|c| {
            c.query_row(
                "SELECT count(*) FROM search_parts_fts WHERE search_parts_fts MATCH ?1",
                [word],
                |r| r.get(0),
            )
            .unwrap()
        })
    }

    fn row(&self, id: &str) -> Option<table::Artifact> {
        self.with(|c| table::get(c, id).unwrap())
    }

    fn publish(&self, id: &str, content_rev: i64, word: &str) {
        let payload = {
            let dir = tempfile::tempdir().unwrap();
            let conn = thelemail_store::db::open_account_db(
                &dir.path().join("offline.db"),
                &thelemail_store::db::generate_db_key(),
                ACCOUNT,
            )
            .unwrap();
            let path =
                thelemail_store::search_db::search_db_path(dir.path(), ACCOUNT, LOCAL).unwrap();
            thelemail_store::search_db::attach(&conn, &path, &[9; 32]).unwrap();
            conn.execute(
                "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
                 sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox','2026-01-01T00:00:00Z','Harbour survey','Mara Calloway','mara@thelemail.test','','t','ok')",
                [id],
            )
            .unwrap();
            Self::store_body(&conn, id, &mime(word));
            artifact::encode(&artifact::read(&conn, id).unwrap().unwrap())
        };
        self.put(id, content_rev, 1, &payload);
    }

    fn put(&self, id: &str, content_rev: i64, extraction_rev: i64, payload: &[u8]) {
        let context = document(id, content_rev, DOCUMENT_EPOCH, extraction_rev);
        let mut s = self.server();
        s.seq += 1;
        let seq = s.seq;
        s.artifacts.insert(
            id.to_owned(),
            Stored {
                content_rev,
                extraction_rev,
                seq,
                bytes: sealed(&context, payload),
            },
        );
    }

    fn state_now(&self) -> SyncState {
        let s = self.server();
        SyncState {
            enabled: s.enabled,
            policy_revision: 1,
            used_bytes: 0,
            used_objects: 0,
            generation: s.generation.as_ref().map(|g| Generation {
                generation_id: g.clone(),
                product_key_epoch: s.min_epoch,
                bundle: base64::engine::general_purpose::STANDARD.encode(bundle(g, s.min_epoch)),
                created_at: String::new(),
            }),
            limits: limits(),
            default_on: false,
        }
    }

    fn log(&self, call: &str) -> Result<(), ApiError> {
        let mut s = self.server();
        s.calls.push(call.to_owned());
        if s.down {
            return Err(ApiError::Network);
        }
        Ok(())
    }

    fn generation_of(bundle: &[u8]) -> (String, i64) {
        let v: serde_json::Value = serde_json::from_slice(bundle).unwrap();
        (
            v["bundleId"].as_str().unwrap().to_owned(),
            v["productKeyEpoch"].as_i64().unwrap(),
        )
    }
}

impl Env for Fake {
    type Session = String;

    async fn state(&self) -> Result<SyncState, ApiError> {
        self.log("state")?;
        Ok(self.state_now())
    }

    async fn enable(&self) -> Result<SyncState, ApiError> {
        self.log("enable")?;
        self.server().enabled = true;
        Ok(self.state_now())
    }

    async fn register(&self, generation: NewGeneration) -> Result<Registered, ApiError> {
        self.log(&format!("register {}", generation.generation_id))?;
        let mut s = self.server();
        if !s.enabled {
            return Err(conflict(ErrorCode::SearchSyncDisabled));
        }
        if generation.product_key_epoch < s.min_epoch {
            return Err(conflict(ErrorCode::SearchProductEpochStale));
        }
        if let Some(winner) = s.race.take() {
            s.generation = Some(winner);
        }
        if s.generation.is_some() {
            return Ok(Registered::Exists);
        }
        s.generation = Some(generation.generation_id.clone());
        Ok(Registered::Created(Generation {
            generation_id: generation.generation_id,
            product_key_epoch: generation.product_key_epoch,
            bundle: generation.bundle,
            created_at: String::new(),
        }))
    }

    async fn list(
        &self,
        generation_id: String,
        after_seq: i64,
        limit: i64,
    ) -> Result<ArtifactPage, ApiError> {
        self.log(&format!("list {after_seq}"))?;
        let s = self.server();
        assert_eq!(s.generation.as_deref(), Some(generation_id.as_str()));
        let mut rows: Vec<(ArtifactKind, &String, &Stored)> = s
            .artifacts
            .iter()
            .map(|(id, a)| (ArtifactKind::Document, id, a))
            .chain(
                s.vectors
                    .iter()
                    .map(|(id, a)| (ArtifactKind::Vectors, id, a)),
            )
            .filter(|(_, _, a)| a.seq > after_seq)
            .collect();
        rows.sort_by_key(|(_, _, a)| a.seq);
        let page: Vec<_> = rows.into_iter().take(limit as usize).collect();
        let through_seq = page.last().map(|(_, _, a)| a.seq).unwrap_or(after_seq);
        let complete = !s
            .artifacts
            .values()
            .chain(s.vectors.values())
            .any(|a| a.seq > through_seq);
        Ok(ArtifactPage {
            items: page
                .into_iter()
                .map(|(kind, id, a)| wire::ArtifactInfo {
                    component_epoch: if kind == ArtifactKind::Vectors {
                        crate::semantic::epoch()
                    } else {
                        DOCUMENT_EPOCH
                    },
                    kind,
                    source_kind: wire::MESSAGE.to_owned(),
                    source_id: id.clone(),
                    content_revision: a.content_rev,
                    extraction_revision: a.extraction_rev,
                    length: a.bytes.len() as i64,
                    sha256: hex::encode(Sha256::digest(&a.bytes)),
                    seq: a.seq,
                })
                .collect(),
            through_seq,
            complete,
        })
    }

    async fn fetch(
        &self,
        _generation_id: String,
        keys: Vec<ArtifactKey>,
    ) -> Result<Vec<Fetched>, ApiError> {
        self.log(&format!("fetch {}", keys.len()))?;
        let s = self.server();
        Ok(keys
            .into_iter()
            .map(|k| {
                let found = if k.kind == ArtifactKind::Vectors {
                    &s.vectors
                } else {
                    &s.artifacts
                }
                .get(&k.source_id)
                .filter(|a| a.content_rev == k.content_revision);
                Fetched {
                    item: FetchItem {
                        kind: k.kind,
                        source_kind: k.source_kind,
                        source_id: k.source_id,
                        content_revision: k.content_revision,
                        component_epoch: k.component_epoch,
                        status: if found.is_some() {
                            FetchStatus::Ready
                        } else {
                            FetchStatus::Gone
                        },
                        extraction_revision: found.map(|a| a.extraction_rev),
                        length: found.map(|a| a.bytes.len() as i64),
                        sha256: found.map(|a| hex::encode(Sha256::digest(&a.bytes))),
                        seq: found.map(|a| a.seq),
                    },
                    bytes: found.map(|a| a.bytes.clone()),
                }
            })
            .collect())
    }

    async fn upload(
        &self,
        _generation_id: String,
        items: Vec<(UploadItem, Vec<u8>)>,
    ) -> Result<UploadResponse, ApiError> {
        self.log(&format!("upload {}", items.len()))?;
        let mut s = self.server();
        let mut results = Vec::new();
        for (item, bytes) in items {
            assert_eq!(item.length, bytes.len() as i64);
            assert_eq!(item.sha256, hex::encode(Sha256::digest(&bytes)));
            let vectors = item.kind == ArtifactKind::Vectors;
            let exists = if vectors {
                s.vectors.contains_key(&item.source_id)
            } else {
                s.artifacts.get(&item.source_id).is_some_and(|a| {
                    a.content_rev == item.content_revision
                        && a.extraction_rev >= item.extraction_revision
                })
            };
            let status = if exists {
                UploadStatus::Exists
            } else {
                s.seq += 1;
                let seq = s.seq;
                let store = if vectors {
                    &mut s.vectors
                } else {
                    &mut s.artifacts
                };
                store.insert(
                    item.source_id.clone(),
                    Stored {
                        content_rev: item.content_revision,
                        extraction_rev: item.extraction_revision,
                        seq,
                        bytes,
                    },
                );
                UploadStatus::Stored
            };
            results.push(UploadResult {
                kind: item.kind.clone(),
                source_kind: item.source_kind.clone(),
                source_id: item.source_id.clone(),
                content_revision: item.content_revision,
                component_epoch: item.component_epoch,
                extraction_revision: item.extraction_revision,
                status,
                seq: Some(s.seq),
            });
            s.uploads.push(item);
        }
        Ok(UploadResponse { results })
    }

    async fn claim(
        &self,
        _generation_id: String,
        kinds: Vec<ArtifactKind>,
        limit: i64,
    ) -> Result<ClaimBatch, ApiError> {
        self.log(&format!("claim {kinds:?} {limit}"))?;
        if self.ticking.lock().unwrap().is_some() {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let expires = self.now() + 600_000;
        let mut s = self.server();
        if let Some(batch) = s.claims.pop_front() {
            return Ok(batch);
        }
        if kinds.contains(&ArtifactKind::Ocr) {
            let open: Vec<(String, i64)> = s
                .offered
                .iter()
                .filter(|(id, _)| !s.taken.contains(id))
                .take(limit as usize)
                .cloned()
                .collect();
            if !open.is_empty() {
                s.taken.extend(open.iter().map(|(id, _)| id.clone()));
                let items: Vec<(&str, i64)> =
                    open.iter().map(|(id, rev)| (id.as_str(), *rev)).collect();
                return Ok(ocr_claim(&format!("o{}", s.calls.len()), &items, expires));
            }
        }
        Ok(ClaimBatch {
            claim_id: String::new(),
            expires_at: String::new(),
            items: Vec::new(),
        })
    }

    async fn renew(&self, _generation_id: String, claim_id: String) -> Result<Renewal, ApiError> {
        self.log(&format!("renew {claim_id}"))?;
        let renewed = self.server().renewed;
        Ok(Renewal {
            claim_id,
            expires_at: jiff::Timestamp::from_millisecond(*self.clock.lock().unwrap() + 600_000)
                .unwrap()
                .to_string(),
            renewed,
        })
    }

    async fn release(
        &self,
        _generation_id: String,
        claim_id: String,
        items: Vec<ClaimReport>,
    ) -> Result<(), ApiError> {
        self.log(&format!("release {claim_id}"))?;
        let mut s = self.server();
        for item in items {
            s.taken.retain(|id| *id != item.source_id);
            if item.outcome == Outcome::Done {
                s.offered.retain(|(id, _)| *id != item.source_id);
            }
            s.releases.push((claim_id.clone(), item));
        }
        Ok(())
    }

    async fn failed(
        &self,
        _generation_id: String,
        _after: Option<String>,
    ) -> Result<FailurePage, ApiError> {
        self.log("failed")?;
        Ok(FailurePage {
            items: std::mem::take(&mut self.server().failures),
            next: None,
        })
    }

    async fn descriptors(&self, ids: Vec<String>) -> Result<DescriptorResponse, ApiError> {
        self.log(&format!("descriptors {}", ids.len()))?;
        let s = self.server();
        Ok(DescriptorResponse {
            results: ids
                .into_iter()
                .map(|id| {
                    let rev = s.revisions.get(&id).copied();
                    DescriptorResult {
                        kind: wire::MESSAGE.to_owned(),
                        status: if rev.is_some() {
                            DescriptorStatus::Ready
                        } else {
                            DescriptorStatus::Deleted
                        },
                        descriptor: rev.map(|content_revision| Descriptor { content_revision }),
                        source_id: id,
                    }
                })
                .collect(),
        })
    }

    async fn open_root(&self, given: Option<Vec<u8>>) -> Result<Opened<String>, RootError> {
        let min = self.server().min_epoch;
        match given {
            Some(given) => {
                let (generation_id, epoch) = Self::generation_of(&given);
                if epoch < min {
                    return Err(RootError::Stale);
                }
                Ok(Opened {
                    session: generation_id.clone(),
                    generation_id,
                    bundle: None,
                })
            }
            None => {
                let generation_id = uuid::Uuid::new_v4().to_string();
                Ok(Opened {
                    session: generation_id.clone(),
                    bundle: Some(bundle(&generation_id, min)),
                    generation_id,
                })
            }
        }
    }

    fn record(&self) -> Option<(String, Vec<u8>)> {
        self.record.lock().unwrap().clone()
    }

    async fn adopt(&self, generation_id: &str, bundle: &[u8]) -> bool {
        *self.record.lock().unwrap() = Some((generation_id.to_owned(), bundle.to_vec()));
        true
    }

    async fn attach(&self) -> bool {
        true
    }

    async fn settled(&self) {}

    async fn seal(
        &self,
        _session: Arc<String>,
        context: ArtifactContext,
        payload: Vec<u8>,
    ) -> Result<Vec<u8>, SealError> {
        Ok(sealed(&context, &payload))
    }

    async fn open(
        &self,
        _session: Arc<String>,
        context: ArtifactContext,
        artifact: Vec<u8>,
    ) -> Result<Vec<u8>, SealError> {
        let head = sealed(&context, b"");
        artifact
            .strip_prefix(head.as_slice())
            .map(<[u8]>::to_vec)
            .ok_or(SealError::Invalid)
    }

    async fn index<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, String> {
        f(&self.conn.lock().unwrap()).map_err(|e| e.to_string())
    }

    async fn fetch_body(&self, id: String) -> Result<(), String> {
        self.fetched.lock().unwrap().push(id.clone());
        let Some(mime) = self.bodies.lock().unwrap().get(&id).cloned() else {
            return Err("unreachable".to_owned());
        };
        self.with(|c| Self::store_body(c, &id, &mime));
        Ok(())
    }

    fn now(&self) -> i64 {
        let passed = self
            .ticking
            .lock()
            .unwrap()
            .map_or(0, |from| from.elapsed().as_millis() as i64);
        *self.clock.lock().unwrap() + passed
    }

    fn has_model(&self) -> bool {
        self.model.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn vectors_changed(&self) {
        self.changed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn ocr(&self) -> bool {
        self.ocr.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn ocr_changed(&self) {
        self.ocr_kicks
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn at(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).unwrap().to_string()
}

fn claim(id: &str, items: &[(&str, i64)], expires: i64) -> ClaimBatch {
    ClaimBatch {
        claim_id: id.to_owned(),
        expires_at: at(expires),
        items: items
            .iter()
            .map(|(source_id, rev)| ClaimItem {
                kind: ArtifactKind::Document,
                source_kind: wire::MESSAGE.to_owned(),
                source_id: (*source_id).to_owned(),
                content_revision: *rev,
            })
            .collect(),
    }
}

async fn ready(fake: &Arc<Fake>) -> Engine<Fake> {
    let mut engine = Engine::new(fake.clone());
    engine.resolve().await.unwrap();
    engine
}

#[tokio::test]
async fn sharing_is_switched_on_and_the_local_generation_registered() {
    let fake = Fake::new();
    fake.server().enabled = false;
    let engine = ready(&fake).await;
    assert_eq!(engine.generation(), Some(LOCAL));
    assert_eq!(
        fake.calls(),
        ["state", "enable", &format!("register {LOCAL}")]
    );
    assert_eq!(fake.server().generation.as_deref(), Some(LOCAL));
}

#[tokio::test]
async fn an_existing_server_generation_is_adopted() {
    let fake = Fake::new();
    fake.server().generation = Some(SERVER.to_owned());
    let engine = ready(&fake).await;
    assert_eq!(engine.generation(), Some(SERVER));
    assert_eq!(fake.record().unwrap().0, SERVER);
    assert!(!fake.calls().iter().any(|c| c.starts_with("register")));
}

#[tokio::test]
async fn a_stale_local_generation_is_replaced_by_a_fresh_one() {
    let fake = Fake::new();
    fake.server().min_epoch = 2;
    let engine = ready(&fake).await;
    let generation = engine.generation().unwrap().to_owned();
    assert_ne!(generation, LOCAL);
    assert_eq!(fake.record().unwrap().0, generation);
    assert_eq!(
        fake.server().generation.as_deref(),
        Some(generation.as_str())
    );
}

#[tokio::test]
async fn a_conflicting_registration_adopts_the_winner() {
    let fake = Fake::new();
    fake.server().race = Some(SERVER.to_owned());
    let engine = ready(&fake).await;
    assert_eq!(engine.generation(), Some(SERVER));
    assert_eq!(fake.record().unwrap().0, SERVER);
    assert_eq!(
        fake.calls(),
        ["state", &format!("register {LOCAL}"), "state"]
    );
}

#[tokio::test]
async fn hydration_indexes_artifacts_without_fetching_bodies() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.message(M2, "2026-01-03T00:00:00Z");
    fake.message(M3, "2026-01-04T00:00:00Z");
    fake.publish(M1, 11, "lighthouse");
    fake.publish(M2, 12, "breakwater");
    fake.publish(M3, 13, "pontoon");
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    assert_eq!(fake.hits("lighthouse"), 1);
    assert_eq!(fake.hits("breakwater"), 1);
    assert_eq!(fake.hits("pontoon"), 1);
    assert!(fake.fetched.lock().unwrap().is_empty());
    assert!(fake.with(|c| table::is_hydrated(c, M1).unwrap()));
    assert!(fake.calls().contains(&"list 2".to_owned()));

    fake.body(M1, "lighthouse");
    assert_eq!(fake.hits("lighthouse"), 1);
    assert_eq!(fake.row(M1).unwrap().state, state::HYDRATED);
}

#[tokio::test]
async fn an_artifact_that_does_not_open_falls_back_to_local_extraction() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.put(M1, 11, 1, b"not a document");
    fake.message(M2, "2026-01-03T00:00:00Z");
    fake.publish(M2, 12, "breakwater");
    fake.server().artifacts.get_mut(M2).unwrap().bytes[0] ^= 1;
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    assert_eq!(fake.row(M1).unwrap().state, state::REJECTED);
    assert_eq!(fake.row(M2).unwrap().state, state::REJECTED);
    assert_eq!(fake.hits("breakwater"), 0);
    assert!(!fake.with(|c| table::is_hydrated(c, M2).unwrap()));

    fake.body(M2, "breakwater");
    assert_eq!(fake.hits("breakwater"), 1);
}

#[tokio::test]
async fn claimed_sources_are_extracted_uploaded_or_released_as_failed() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.message(M2, "2026-01-03T00:00:00Z");
    fake.remote_body(M1, "lighthouse");
    fake.server()
        .claims
        .push_back(claim("c1", &[(M1, 21), (M2, 22)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();

    assert_eq!(engine.round().await.unwrap(), Round::Busy);
    assert!(fake.calls().contains(&"claim [Document] 50".to_owned()));
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    {
        let s = fake.server();
        let uploads: Vec<_> = s
            .uploads
            .iter()
            .map(|u| (u.source_id.as_str(), u.content_revision))
            .collect();
        assert_eq!(uploads, [(M1, 21)]);
        assert_eq!(s.uploads[0].component_epoch, DOCUMENT_EPOCH);
        assert_eq!(s.releases.len(), 1);
        let (claim_id, report) = &s.releases[0];
        assert_eq!(claim_id, "c1");
        assert_eq!(report.source_id, M2);
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.reason.as_deref(), Some("body"));
    }
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
    assert_eq!(fake.hits("lighthouse"), 1);
    let stored = fake.server().artifacts.get(M1).unwrap().bytes.clone();
    let context = document(M1, 21, DOCUMENT_EPOCH, 1);
    let plain = fake.open(Arc::default(), context, stored).await.unwrap();
    assert_eq!(
        artifact::decode(&plain).unwrap().subject.as_deref(),
        Some("Harbour survey")
    );
}

#[tokio::test]
async fn local_results_skip_sources_that_gained_an_artifact() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.message(M2, "2026-01-03T00:00:00Z");
    fake.message(M3, "2026-01-04T00:00:00Z");
    fake.body(M1, "lighthouse");
    fake.body(M2, "breakwater");
    fake.body(M3, "pontoon");
    {
        let mut s = fake.server();
        s.revisions.insert(M1.to_owned(), 31);
        s.revisions.insert(M2.to_owned(), 32);
    }
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    fake.publish(M2, 32, "breakwater");

    assert!(engine.publish().await.unwrap());
    {
        let s = fake.server();
        let uploads: Vec<_> = s
            .uploads
            .iter()
            .map(|u| (u.source_id.as_str(), u.content_revision))
            .collect();
        assert_eq!(uploads, [(M1, 31)]);
        assert!(s.calls.contains(&"descriptors 2".to_owned()));
    }
    assert_eq!(fake.row(M1).unwrap().state, state::UPLOADED);
    assert_eq!(fake.row(M2).unwrap().state, state::UPLOADED);
    assert_eq!(fake.row(M3).unwrap().state, state::LOCAL);
    assert!(!engine.publish().await.unwrap());
}

#[tokio::test]
async fn claims_near_expiry_are_renewed_and_dropped_when_lost() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.server()
        .claims
        .push_back(claim("c1", &[(M1, 21)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.round().await.unwrap();
    assert!(!fake.calls().iter().any(|c| c.starts_with("renew")));

    *fake.clock.lock().unwrap() = NOW + 400_000;
    fake.server().renewed = 1;
    engine.round().await.unwrap();
    assert!(fake.calls().contains(&"renew c1".to_owned()));
    let held = fake.with(|c| table::held(c).unwrap());
    assert_eq!(held[0].expires_at, NOW + 1_000_000);

    *fake.clock.lock().unwrap() = NOW + 800_000;
    fake.server().renewed = 0;
    engine.round().await.unwrap();
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
}

#[tokio::test]
async fn server_failures_mark_local_coverage_failed() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.server().failures.push(ClaimFailure {
        kind: ArtifactKind::Document,
        source_kind: wire::MESSAGE.to_owned(),
        source_id: M1.to_owned(),
        content_revision: 21,
        reason: "decrypt".to_owned(),
    });
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.round().await.unwrap();
    let row = fake.row(M1).unwrap();
    assert_eq!(row.state, state::FAILED);
    assert_eq!(row.reason.as_deref(), Some("decrypt"));
}

#[tokio::test]
async fn held_claims_are_released_on_stop() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.server()
        .claims
        .push_back(claim("c1", &[(M1, 21)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.round().await.unwrap();
    engine.release_all().await;
    {
        let s = fake.server();
        assert_eq!(s.releases.len(), 1);
        assert_eq!(s.releases[0].1.outcome, Outcome::Released);
        assert_eq!(s.releases[0].1.reason, None);
    }
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
}

#[tokio::test]
async fn going_offline_stops_the_round_and_a_generation_change_regenerates() {
    let fake = Fake::new();
    let mut engine = ready(&fake).await;
    fake.server().down = true;
    assert_eq!(engine.hydrate().await, Err(Stop::Offline));
    assert_eq!(
        stop_of(&conflict(ErrorCode::SearchGenerationChanged)),
        Stop::Regenerate
    );
    assert_eq!(
        stop_of(&conflict(ErrorCode::SearchSyncDisabled)),
        Stop::Regenerate
    );
    assert_eq!(
        stop_of(&conflict(ErrorCode::SearchProductEpochStale)),
        Stop::Regenerate
    );
}

const SERVER_REV: i64 = 21;

fn embed_locally(fake: &Fake, id: &str) -> i64 {
    fake.with(|c| {
        vectors::adopt(c, crate::semantic::epoch(), crate::semantic::model_id()).unwrap();
        vectors::seed(c).unwrap();
        let (source, content_rev): (i64, i64) = c
            .query_row(
                "SELECT id, content_rev FROM search_sources WHERE source_id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let (_, parts) = vectors::input(c, source).unwrap();
        let part = &parts[0];
        let mut v = [0.0f32; thelemail_embed::DIMENSIONS];
        v[3] = 1.0;
        let passage = thelemail_search::passages::LocalPassage {
            field: i64::from(part.field),
            attachment_id: None,
            place: None,
            refs: vec![thelemail_search::passages::LocalRef {
                part: part.ordinal,
                start: 0,
                end: thelemail_embed::utf16_len(&part.text) as i64,
            }],
            vector: thelemail_embed::encode_half(&v),
        };
        assert!(
            vectors::put(
                c,
                source,
                content_rev,
                crate::semantic::epoch(),
                &[passage],
                None
            )
            .unwrap()
        );
        content_rev
    })
}

fn upload_row(fake: &Fake, id: &str) -> Option<(i64, i64)> {
    fake.with(|c| {
        c.query_row(
            "SELECT u.state, u.rev FROM search_vector_uploads u
             JOIN search_sources s ON s.id = u.source WHERE s.source_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok()
    })
}

#[tokio::test]
async fn embedded_sources_upload_their_vectors_only_with_a_model() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "harbour");
    embed_locally(&fake, M1);
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.round().await.unwrap();
    assert!(fake.server().vectors.is_empty());

    fake.model.store(true, std::sync::atomic::Ordering::SeqCst);
    engine.hydrate().await.unwrap();
    engine.upload_vectors().await.unwrap();
    assert!(fake.server().vectors.is_empty());

    fake.publish(M1, SERVER_REV, "harbour");
    engine.hydrate().await.unwrap();
    engine.upload_vectors().await.unwrap();
    let s = fake.server();
    let sent: Vec<_> = s
        .uploads
        .iter()
        .filter(|u| u.kind == ArtifactKind::Vectors)
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].source_id, M1);
    assert_eq!(sent[0].content_revision, SERVER_REV);
    assert_eq!(sent[0].component_epoch, crate::semantic::epoch());
    assert_eq!(sent[0].extraction_revision, 1);
    drop(s);
    assert_eq!(upload_row(&fake, M1), Some((upload::CLEAN, 1)));
}

#[tokio::test]
async fn another_devices_vectors_are_hydrated_instead_of_embedded() {
    let first = Fake::new();
    first.message(M1, "2026-01-02T00:00:00Z");
    first.body(M1, "harbour");
    first.publish(M1, SERVER_REV, "harbour");
    embed_locally(&first, M1);
    first.model.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut engine = ready(&first).await;
    engine.hydrate().await.unwrap();
    engine.upload_vectors().await.unwrap();
    assert_eq!(first.server().vectors.len(), 1);
    let shared = first.server().vectors.clone();
    let documents = first.server().artifacts.clone();
    let seq = first.server().seq;

    let second = Fake::new();
    second.message(M1, "2026-01-02T00:00:00Z");
    second.body(M1, "harbour");
    second.message(M2, "2026-01-03T00:00:00Z");
    second.body(M2, "lighthouse");
    second.with(|c| {
        vectors::adopt(c, crate::semantic::epoch(), crate::semantic::model_id()).unwrap();
        vectors::seed(c).unwrap();
    });
    {
        let mut s = second.server();
        s.vectors = shared;
        s.artifacts = documents;
        s.seq = seq;
    }
    second
        .model
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut engine = ready(&second).await;
    engine.hydrate().await.unwrap();

    let pending = second.with(|c| vectors::pending(c, 10).unwrap());
    let ids: Vec<String> = second.with(|c| {
        pending
            .iter()
            .map(|p| {
                c.query_row(
                    "SELECT source_id FROM search_sources WHERE id = ?1",
                    [p.id],
                    |r| r.get(0),
                )
                .unwrap()
            })
            .collect()
    });
    assert_eq!(ids, [M2]);
    assert_eq!(upload_row(&second, M1), Some((upload::CLEAN, 1)));
    let passages: i64 = second.with(|c| {
        c.query_row("SELECT count(*) FROM search_passages", [], |r| r.get(0))
            .unwrap()
    });
    assert_eq!(passages, 1);
    assert!(second.changed.load(std::sync::atomic::Ordering::SeqCst) > 0);
}

#[tokio::test]
async fn a_vectors_payload_for_other_text_is_rejected() {
    let first = Fake::new();
    first.message(M1, "2026-01-02T00:00:00Z");
    first.body(M1, "harbour");
    first.publish(M1, SERVER_REV, "harbour");
    embed_locally(&first, M1);
    first.model.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut engine = ready(&first).await;
    engine.hydrate().await.unwrap();
    engine.upload_vectors().await.unwrap();
    assert_eq!(first.server().vectors.len(), 1);
    let shared = first.server().vectors.clone();
    let documents = first.server().artifacts.clone();
    let seq = first.server().seq;

    let second = Fake::new();
    second.message(M1, "2026-01-02T00:00:00Z");
    second.body(M1, "lighthouse");
    second.with(|c| {
        vectors::adopt(c, crate::semantic::epoch(), crate::semantic::model_id()).unwrap();
        vectors::seed(c).unwrap();
    });
    {
        let mut s = second.server();
        s.vectors = shared;
        s.artifacts = documents;
        s.seq = seq;
    }
    second
        .model
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut engine = ready(&second).await;
    engine.hydrate().await.unwrap();
    assert_eq!(second.with(|c| vectors::pending(c, 10).unwrap()).len(), 1);
    let state: i64 = second.with(|c| {
        c.query_row(
            "SELECT state FROM search_vector_index WHERE source_id = ?1",
            [M1],
            |r| r.get(0),
        )
        .unwrap()
    });
    assert_eq!(state, vector_index::REJECTED);
}

#[tokio::test]
async fn a_vectors_claim_held_across_a_restart_still_uploads() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "harbour");
    fake.model.store(true, std::sync::atomic::Ordering::SeqCst);
    embed_locally(&fake, M1);
    fake.with(|c| {
        c.execute(
            "UPDATE search_vector_uploads SET state = ?1, rev = 0",
            [upload::CLEAN],
        )
        .unwrap();
        table::hold(
            c,
            "v0",
            NOW + 600_000,
            &[(claim::VECTORS, M1.to_owned(), SERVER_REV)],
        )
        .unwrap();
    });
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..5 {
        engine.round().await.unwrap();
    }
    assert_eq!(upload_row(&fake, M1), Some((upload::CLEAN, 1)));
    assert!(
        fake.server()
            .uploads
            .iter()
            .any(|u| u.kind == ArtifactKind::Vectors && u.content_revision == SERVER_REV)
    );
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
}

#[tokio::test]
async fn claimed_vectors_settle_once_uploaded() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "harbour");
    fake.model.store(true, std::sync::atomic::Ordering::SeqCst);
    let local = embed_locally(&fake, M1);
    assert_ne!(local, SERVER_REV);
    fake.with(|c| {
        c.execute(
            "UPDATE search_vector_uploads SET state = ?1",
            [upload::CLEAN],
        )
        .unwrap()
    });
    let mut batch = claim("v1", &[(M1, SERVER_REV)], NOW + 600_000);
    batch.items[0].kind = ArtifactKind::Vectors;
    fake.server().claims.push_back(batch);
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    assert!(fake.server().vectors.is_empty());
    for _ in 0..5 {
        engine.round().await.unwrap();
    }
    assert!(
        fake.calls()
            .contains(&"claim [Document, Vectors] 20".to_owned())
    );
    assert_eq!(upload_row(&fake, M1), Some((upload::CLEAN, 1)));
    assert_eq!(fake.server().vectors.len(), 1);
    assert!(
        fake.server()
            .uploads
            .iter()
            .any(|u| u.kind == ArtifactKind::Vectors && u.content_revision == SERVER_REV)
    );
    assert!(fake.server().releases.is_empty());
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
}

#[tokio::test]
async fn vectors_failures_from_the_server_fail_the_local_source() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "harbour");
    fake.model.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.with(|c| {
        vectors::adopt(c, crate::semantic::epoch(), crate::semantic::model_id()).unwrap();
        vectors::seed(c).unwrap();
    });
    fake.server().failures.push(ClaimFailure {
        kind: ArtifactKind::Vectors,
        source_kind: wire::MESSAGE.to_owned(),
        source_id: M1.to_owned(),
        content_revision: SERVER_REV,
        reason: "tooLarge".to_owned(),
    });
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.sync_failed().await.unwrap();
    let state: (i64, Option<String>) = fake.with(|c| {
        c.query_row(
            "SELECT c.state, c.reason FROM search_coverage c JOIN search_sources s ON s.id = c.source
             WHERE s.source_id = ?1 AND c.dimension = ?2",
            params![M1, thelemail_search::types::dimension::SEMANTIC],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    });
    assert_eq!(
        state,
        (
            thelemail_search::types::coverage::FAILED,
            Some("tooLarge".to_owned())
        )
    );
}

const OCR_REV: i64 = 751;

fn unreadable(fake: &Fake) {
    fake.with(|c| {
        let due = thelemail_search::attachments::due(c, i64::MAX, 1)
            .unwrap()
            .remove(0);
        thelemail_search::attachments::settle(
            c,
            &due,
            thelemail_search::types::coverage::UNSUPPORTED,
            None,
            &[],
        )
        .unwrap();
    });
}

fn outcomes(fake: &Fake) -> Vec<Outcome> {
    fake.server()
        .releases
        .iter()
        .map(|(_, r)| r.outcome.clone())
        .collect()
}

#[tokio::test]
async fn an_ocr_claim_with_nothing_to_read_is_reported_done() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "lighthouse");
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..3 {
        engine.round().await.unwrap();
    }
    assert!(
        fake.calls()
            .contains(&"claim [Document, Ocr] 50".to_owned())
    );
    assert_eq!(fake.ocr_kicks.load(std::sync::atomic::Ordering::SeqCst), 1);
    let s = fake.server();
    assert_eq!(s.releases.len(), 1);
    let (claim_id, report) = &s.releases[0];
    assert_eq!(claim_id, "c1");
    assert_eq!(report.kind, ArtifactKind::Ocr);
    assert_eq!(report.outcome, Outcome::Done);
    drop(s);
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
}

#[tokio::test]
async fn an_ocr_claim_waits_for_the_scan_then_reseals_and_reports_done() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.with(|c| Fake::store_body(c, M1, &scan_mime("lighthouse")));
    fake.publish(M1, OCR_REV, "lighthouse");
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    fake.with(|c| {
        let due = thelemail_search::attachments::due(c, i64::MAX, 1)
            .unwrap()
            .remove(0);
        thelemail_search::attachments::settle(
            c,
            &due,
            thelemail_search::types::coverage::UNSUPPORTED,
            None,
            &[],
        )
        .unwrap();
        thelemail_search::attachments::ocr_candidate(c, M1, &due.attachment_id, due.content_rev)
            .unwrap();
    });
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    engine.round().await.unwrap();
    for _ in 0..3 {
        engine.round().await.unwrap();
    }
    assert!(fake.server().releases.is_empty());

    fake.with(|c| {
        let row = thelemail_search::attachments::ocr_due(c, i64::MAX, 1, true)
            .unwrap()
            .remove(0);
        let step = crate::ocr_text::step_of(thelemail_preview_proto::OcrPage::Page {
            page: 1,
            pages: 1,
            text: "Rechnung Hafengebühr".to_owned(),
            confidence: 91,
            reduced: false,
            image: true,
        });
        assert!(crate::ocr_text::apply(c, &row, &step, 40).unwrap());
    });
    assert_eq!(fake.hits("Rechnung"), 1);
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    let stored = {
        let s = fake.server();
        assert_eq!(s.uploads.last().unwrap().source_id, M1);
        assert_eq!(s.releases.len(), 1);
        assert_eq!(s.releases[0].1.kind, ArtifactKind::Ocr);
        assert_eq!(s.releases[0].1.outcome, Outcome::Done);
        s.artifacts.get(M1).unwrap().clone()
    };
    let context = document(
        M1,
        stored.content_rev,
        DOCUMENT_EPOCH,
        stored.extraction_rev,
    );
    let plain = fake
        .open(Arc::default(), context, stored.bytes)
        .await
        .unwrap();
    let doc = artifact::decode(&plain).unwrap();
    let ocr = &doc.ocr_states[0];
    assert_eq!(
        (ocr.state, ocr.confidence, ocr.low),
        (thelemail_search::types::coverage::COMPLETE, 91, false)
    );
    assert!(
        doc.parts
            .iter()
            .any(|p| p.place.as_deref() == Some("ocr:image"))
    );
}

#[tokio::test]
async fn ocr_failures_from_the_server_never_fail_the_document() {
    let fake = Fake::new();
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "lighthouse");
    fake.server().failures.push(ClaimFailure {
        kind: ArtifactKind::Ocr,
        source_kind: wire::MESSAGE.to_owned(),
        source_id: M1.to_owned(),
        content_revision: 21,
        reason: "failed".to_owned(),
    });
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    engine.round().await.unwrap();
    assert!(fake.row(M1).is_none_or(|a| a.state != table::state::FAILED));
}

#[tokio::test]
async fn an_ocr_claim_waits_while_the_attachment_is_still_to_be_read() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.with(|c| Fake::store_body(c, M1, &scan_mime("lighthouse")));
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    assert!(outcomes(&fake).is_empty());
    assert_eq!(fake.with(|c| table::held(c).unwrap()).len(), 1);
}

#[tokio::test]
async fn an_ocr_claim_picks_up_attachments_settled_before_ocr_existed() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.with(|c| Fake::store_body(c, M1, &scan_mime("lighthouse")));
    unreadable(&fake);
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    assert!(outcomes(&fake).is_empty());
    let due = fake.with(|c| thelemail_search::attachments::ocr_due(c, i64::MAX, 5, true).unwrap());
    assert_eq!(due.len(), 1);
}

#[tokio::test]
async fn an_ocr_claim_on_a_shared_document_waits_for_its_images() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    let payload = {
        let other = Fake::new();
        other.message(M1, "2026-01-02T00:00:00Z");
        other.with(|c| Fake::store_body(c, M1, &scan_mime("lighthouse")));
        unreadable(&other);
        other.with(|c| artifact::encode(&artifact::read(c, M1).unwrap().unwrap()))
    };
    fake.put(M1, OCR_REV, 1, &payload);
    fake.bodies
        .lock()
        .unwrap()
        .insert(M1.to_owned(), scan_mime("lighthouse"));
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    assert_eq!(fake.hits("lighthouse"), 1);
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    assert!(outcomes(&fake).is_empty());
    let due = fake.with(|c| thelemail_search::attachments::ocr_due(c, i64::MAX, 5, true).unwrap());
    assert_eq!(due.len(), 1);
    assert_eq!(*fake.fetched.lock().unwrap(), [M1]);
}

#[tokio::test]
async fn an_ocr_claim_is_handed_back_when_the_body_cannot_be_fetched() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    let payload = {
        let other = Fake::new();
        other.message(M1, "2026-01-02T00:00:00Z");
        other.with(|c| Fake::store_body(c, M1, &scan_mime("lighthouse")));
        unreadable(&other);
        other.with(|c| artifact::encode(&artifact::read(c, M1).unwrap().unwrap()))
    };
    fake.put(M1, OCR_REV, 1, &payload);
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    assert_eq!(fake.hits("lighthouse"), 1);
    for _ in 0..4 {
        engine.round().await.unwrap();
    }
    assert_eq!(outcomes(&fake), [Outcome::Released]);
    assert!(fake.with(|c| table::held(c).unwrap()).is_empty());
    assert!(engine.claim_at > NOW);
}

#[tokio::test]
async fn an_ocr_claim_for_an_older_revision_is_released() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.publish(M1, OCR_REV + 1, "lighthouse");
    fake.server()
        .claims
        .push_back(ocr_claim("c1", &[(M1, OCR_REV)], NOW + 600_000));
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..2 {
        engine.round().await.unwrap();
    }
    assert_eq!(outcomes(&fake), vec![Outcome::Released]);
}

fn claims_made(fake: &Fake) -> usize {
    fake.calls()
        .iter()
        .filter(|c| c.starts_with("claim "))
        .count()
}

async fn run_for(fake: &Arc<Fake>, time: Duration) {
    *fake.ticking.lock().unwrap() = Some(tokio::time::Instant::now());
    let engine = Arc::new(tokio::sync::Mutex::new(Engine::new(fake.clone())));
    let cancel = CancellationToken::new();
    let (first, _ready) = watch::channel(false);
    let wake = Arc::new(tokio::sync::Notify::new());
    let task = tokio::spawn(run(
        engine,
        fake.clone(),
        cancel.clone(),
        first,
        wake.clone(),
    ));
    let until = tokio::time::Instant::now() + time;
    while tokio::time::Instant::now() < until && claims_made(fake) < 1_000 {
        tokio::time::sleep(Duration::from_secs(5)).await;
        wake.notify_one();
    }
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn work_this_device_cannot_do_is_not_claimed_in_a_loop() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.server().offered = vec![(M1.to_owned(), 751), (M2.to_owned(), 752)];
    run_for(&fake, Duration::from_secs(3_600)).await;
    let made = claims_made(&fake);
    assert!((2..=12).contains(&made), "{made} claims in an hour");
    assert!(outcomes(&fake).iter().all(|o| *o == Outcome::Released));
}

#[tokio::test(start_paused = true)]
async fn a_mailbox_without_images_is_finished_and_left_alone() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    for (id, rev) in [(M1, 751), (M2, 752), (M3, 753)] {
        fake.message(id, "2026-01-02T00:00:00Z");
        fake.publish(id, rev, "lighthouse");
        fake.server().offered.push((id.to_owned(), rev));
    }
    run_for(&fake, Duration::from_secs(300)).await;
    assert_eq!(outcomes(&fake), vec![Outcome::Done; 3]);
    assert!(fake.server().offered.is_empty());
}

#[tokio::test]
async fn new_mail_is_still_shared_while_claiming_is_paused() {
    let fake = Fake::new();
    fake.ocr.store(true, std::sync::atomic::Ordering::SeqCst);
    fake.server().offered = vec![(M2.to_owned(), 752)];
    let mut engine = ready(&fake).await;
    engine.hydrate().await.unwrap();
    for _ in 0..3 {
        engine.round().await.unwrap();
    }
    assert_eq!(claims_made(&fake), 1);
    fake.message(M1, "2026-01-02T00:00:00Z");
    fake.body(M1, "lighthouse");
    fake.server().revisions.insert(M1.to_owned(), 751);
    engine.round().await.unwrap();
    assert_eq!(fake.server().uploads.len(), 1);
    assert_eq!(claims_made(&fake), 1);
    *fake.clock.lock().unwrap() += BACKOFF_MIN.as_millis() as i64;
    for _ in 0..2 {
        engine.round().await.unwrap();
    }
    assert_eq!(claims_made(&fake), 2);
}
