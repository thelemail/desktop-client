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
    seq: i64,
    claims: VecDeque<ClaimBatch>,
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
        let mut rows: Vec<(&String, &Stored)> = s
            .artifacts
            .iter()
            .filter(|(_, a)| a.seq > after_seq)
            .collect();
        rows.sort_by_key(|(_, a)| a.seq);
        let page: Vec<_> = rows.into_iter().take(limit as usize).collect();
        let through_seq = page.last().map(|(_, a)| a.seq).unwrap_or(after_seq);
        let complete = !s.artifacts.values().any(|a| a.seq > through_seq);
        Ok(ArtifactPage {
            items: page
                .into_iter()
                .map(|(id, a)| wire::ArtifactInfo {
                    kind: ArtifactKind::Document,
                    source_kind: wire::MESSAGE.to_owned(),
                    source_id: id.clone(),
                    content_revision: a.content_rev,
                    component_epoch: DOCUMENT_EPOCH,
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
                let found = s
                    .artifacts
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
            let status = if s.artifacts.contains_key(&item.source_id) {
                UploadStatus::Exists
            } else {
                s.seq += 1;
                let seq = s.seq;
                s.artifacts.insert(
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
        Ok(self.server().claims.pop_front().unwrap_or(ClaimBatch {
            claim_id: String::new(),
            expires_at: String::new(),
            items: Vec::new(),
        }))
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
        *self.clock.lock().unwrap()
    }

    fn has_model(&self) -> bool {
        false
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
