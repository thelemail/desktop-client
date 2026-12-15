use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::params;
use thelemail_embed::PassageRef;
use thelemail_search::types::dimension;

use super::*;
use std::path::PathBuf;

const ACCOUNT: &str = "11111111-2222-4333-8444-555555555555";
const GENERATION: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const A: &str = "bbbbbbbb-0000-4000-8000-000000000001";
const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
const C: &str = "bbbbbbbb-0000-4000-8000-000000000003";
const NOW: i64 = 1_800_000_000_000;

struct Db {
    conn: Mutex<Connection>,
    _dir: tempfile::TempDir,
}

impl Index for Db {
    fn with<T>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        f(&self.conn.lock().unwrap()).map_err(|e| e.to_string())
    }
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let conn = thelemail_store::db::open_account_db(
            &dir.path().join("offline.db"),
            &thelemail_store::db::generate_db_key(),
            ACCOUNT,
        )
        .unwrap();
        let path =
            thelemail_store::search_db::search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
        thelemail_store::search_db::attach(&conn, &path, &[7; 32]).unwrap();
        Self {
            conn: Mutex::new(conn),
            _dir: dir,
        }
    }

    fn message(&self, id: &str, at: &str, word: &str) {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
             sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox',?2,?3,'Mara Calloway','mara@thelemail.test','','t','ok')",
            params![id, at, word],
        )
        .unwrap();
        let mime = format!(
            "From: Mara Calloway <mara@thelemail.test>\r\nSubject: {word}\r\n\
             Content-Type: text/plain\r\n\r\n{word}\r\n"
        );
        conn.execute(
            "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
             SELECT rowid, ?2, '', ?3, 't' FROM messages WHERE id = ?1",
            params![id, mime.as_bytes(), mime.len() as i64],
        )
        .unwrap();
        thelemail_store::index::refresh(&conn, id).unwrap();
    }

    fn semantic(&self, id: &str) -> (i64, i64, Option<String>) {
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT c.state, c.failures, c.reason FROM search_coverage c
                 JOIN search_sources s ON s.id = c.source
                 WHERE s.source_id = ?1 AND c.dimension = ?2",
                params![id, dimension::SEMANTIC],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
    }

    fn live(&self) -> Option<i64> {
        self.conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT value FROM search_meta WHERE key = 'semantic_live'",
                [],
                |r| r.get(0),
            )
            .ok()
    }

    fn set_semantic(&self, id: &str, state: i64, reason: Option<&str>) {
        self.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE search_coverage SET state = ?1, reason = ?2
                 WHERE dimension = ?3 AND source = (SELECT id FROM search_sources WHERE source_id = ?4)",
                params![state, reason, dimension::SEMANTIC, id],
            )
            .unwrap();
    }

    fn three() -> Self {
        let db = Self::new();
        db.message(A, "2026-03-03T00:00:00Z", "harbour");
        db.message(B, "2026-03-02T00:00:00Z", "lighthouse");
        db.message(C, "2026-03-01T00:00:00Z", "ferry");
        assert_eq!(prepare(&db, NOW).unwrap(), None);
        db
    }
}

#[derive(Default)]
struct Fake {
    broken: Vec<&'static str>,
    load: Option<Failure>,
    stop_after_passages: Option<Arc<AtomicBool>>,
    calls: Vec<String>,
}

impl Embedder for Fake {
    fn passages(
        &mut self,
        _subject: Option<&str>,
        parts: &[SourcePart],
    ) -> Result<Vec<Passage>, Failure> {
        if let Some(failure) = self.load {
            return Err(failure);
        }
        let text: String = parts.iter().map(|p| p.text.as_str()).collect();
        self.calls.push(text.clone());
        if self.broken.iter().any(|w| text.contains(w)) {
            return Err(Failure::Invalid);
        }
        if let Some(flag) = &self.stop_after_passages {
            flag.store(true, Ordering::SeqCst);
        }
        let part = &parts[0];
        Ok(vec![Passage {
            field: part.field,
            attachment_id: None,
            place: None,
            ids: vec![0, 1, 2],
            refs: vec![PassageRef {
                part: part.ordinal,
                start: 0,
                end: thelemail_embed::utf16_len(&part.text),
            }],
        }])
    }

    fn vector(&mut self, _ids: &[u32]) -> Result<[f32; DIMENSIONS], Failure> {
        let mut v = [0.0; DIMENSIONS];
        v[0] = 1.0;
        Ok(v)
    }

    fn reset(&mut self) {}
}

fn never() -> bool {
    false
}

#[test]
fn a_source_the_model_keeps_failing_on_fails_after_three_attempts_and_the_rest_go_live() {
    let db = Db::three();
    let mut model = Fake {
        broken: vec!["harbour"],
        ..Fake::default()
    };
    assert_eq!(pass(&db, &mut model, NOW, &never).unwrap(), Pass::Idle);
    assert_eq!(
        model.calls.iter().filter(|c| c.contains("harbour")).count(),
        MAX_FAILURES as usize
    );
    assert_eq!(db.semantic(A).0, coverage::FAILED);
    assert_eq!(db.semantic(A).2.as_deref(), Some("invalid"));
    assert_eq!(db.semantic(B).0, coverage::COMPLETE);
    assert_eq!(db.semantic(C).0, coverage::COMPLETE);
    assert_eq!(db.live(), Some(epoch()));
}

#[test]
fn a_cancelled_embed_refunds_its_attempt() {
    let db = Db::three();
    let stop = Arc::new(AtomicBool::new(false));
    let mut model = Fake {
        stop_after_passages: Some(stop.clone()),
        ..Fake::default()
    };
    let cancelled = || stop.load(Ordering::SeqCst);
    assert_eq!(
        pass(&db, &mut model, NOW, &cancelled).unwrap(),
        Pass::Stopped
    );
    assert_eq!(db.semantic(A), (coverage::PENDING, 0, None));
    assert_eq!(db.live(), None);
}

#[test]
fn retry_puts_failed_sources_back_with_a_clean_slate() {
    let db = Db::three();
    let mut model = Fake {
        broken: vec!["harbour"],
        ..Fake::default()
    };
    pass(&db, &mut model, NOW, &never).unwrap();
    assert_eq!(db.semantic(A).0, coverage::FAILED);
    clear_mark(&db).unwrap();
    assert_eq!(db.semantic(A), (coverage::PENDING, 0, None));
    pass(&db, &mut Fake::default(), NOW, &never).unwrap();
    assert_eq!(db.semantic(A).0, coverage::COMPLETE);
}

#[test]
fn finished_failed_and_limited_sources_let_the_epoch_go_live() {
    let db = Db::three();
    db.set_semantic(B, coverage::FAILED, Some("invalid"));
    db.set_semantic(C, coverage::RESOURCE_LIMITED, Some("tooMany"));
    assert_eq!(
        pass(&db, &mut Fake::default(), NOW, &never).unwrap(),
        Pass::Idle
    );
    assert_eq!(db.semantic(A).0, coverage::COMPLETE);
    assert_eq!(db.live(), Some(epoch()));
}

#[test]
fn one_pending_source_keeps_the_previous_epoch() {
    let db = Db::three();
    let stop = Arc::new(AtomicBool::new(false));
    let mut model = Fake {
        stop_after_passages: Some(stop.clone()),
        ..Fake::default()
    };
    let cancelled = || stop.load(Ordering::SeqCst);
    pass(&db, &mut model, NOW, &cancelled).unwrap();
    db.with(store::promote).unwrap();
    assert_eq!(db.live(), None);
}

#[test]
fn a_model_that_does_not_fit_marks_the_device_until_retry() {
    let db = Db::three();
    let mut model = Fake {
        load: Some(Failure::Memory),
        ..Fake::default()
    };
    assert_eq!(
        pass(&db, &mut model, NOW, &never).unwrap(),
        Pass::Unavailable(Failure::Memory)
    );
    assert_eq!(db.semantic(A), (coverage::PENDING, 0, None));
    assert_eq!(prepare(&db, NOW + 1).unwrap(), Some(Failure::Memory));
    assert_eq!(prepare(&db, NOW + UNAVAILABLE_RETRY).unwrap(), None);
    db.with(|c| store::set_unavailable(c, Some((NOW, failure_code(Failure::Runtime)))))
        .unwrap();
    assert_eq!(prepare(&db, NOW + 1).unwrap(), Some(Failure::Runtime));
    clear_mark(&db).unwrap();
    assert_eq!(prepare(&db, NOW + 1).unwrap(), None);
    assert_eq!(
        pass(&db, &mut Fake::default(), NOW, &never).unwrap(),
        Pass::Idle
    );
    assert_eq!(db.live(), Some(epoch()));
}

#[test]
fn oversized_sources_are_resource_limited_with_the_reason() {
    let db = Db::three();
    let mut model = Fake {
        load: Some(Failure::TooMany),
        ..Fake::default()
    };
    assert_eq!(pass(&db, &mut model, NOW, &never).unwrap(), Pass::Idle);
    assert_eq!(
        db.semantic(B),
        (coverage::RESOURCE_LIMITED, 1, Some("tooMany".to_owned()))
    );
    assert_eq!(db.live(), Some(epoch()));
}

fn staged_model() -> Option<PathBuf> {
    let cache = std::env::var_os("THELEMAIL_MODEL_CACHE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache/thelemail/models"))
        })?;
    let dir = tempfile::tempdir().ok()?.keep();
    for id in [AssetId::Model, AssetId::Tokenizer, AssetId::TokenizerConfig] {
        let asset = MANIFEST.asset(id);
        let from = cache.join(&asset.sha256);
        if !from.exists() {
            return None;
        }
        let to = asset_path(&dir, id);
        std::fs::hard_link(&from, &to)
            .or_else(|_| std::fs::copy(&from, &to).map(|_| ()))
            .ok()?;
    }
    Some(dir)
}

#[test]
fn the_real_model_finds_mail_by_meaning() {
    let required = std::env::var("THELEMAIL_EMBED").as_deref() == Ok("require");
    let ready = std::env::var_os("ORT_DYLIB_PATH").is_some();
    let Some(dir) = staged_model().filter(|_| ready) else {
        assert!(
            !required,
            "THELEMAIL_EMBED=require but the model is missing"
        );
        return;
    };
    let semantic = Semantic::new(dir);
    let db = Db::new();
    db.message(
        A,
        "2026-03-03T00:00:00Z",
        "The ferry to the island leaves from pier four every morning",
    );
    db.message(
        B,
        "2026-03-02T00:00:00Z",
        "Your quarterly invoice is attached, payment is due in thirty days",
    );
    db.message(
        C,
        "2026-03-01T00:00:00Z",
        "Boat crossings run hourly in summer, see the sailing schedule",
    );
    assert_eq!(prepare(&db, NOW).unwrap(), None);
    assert_eq!(
        pass(&db, &mut Shared(&semantic), NOW, &never).unwrap(),
        Pass::Idle
    );
    assert_eq!(db.live(), Some(epoch()));
    let vector = semantic.query("ship timetable").unwrap();
    let conn = db.conn.lock().unwrap();
    let query = crate::search::parse("ship timetable").unwrap();
    let mut engine = thelemail_search::engine::Engine::new();
    let exact = engine
        .run(
            &conn,
            &query,
            &Default::default(),
            thelemail_search::engine::QueryOptions::new(
                thelemail_search::compile::Sort::Relevance,
                thelemail_search::compile::Grouping::Thread,
            ),
        )
        .unwrap();
    let summary = engine
        .meaning(
            &conn,
            &query,
            &Default::default(),
            thelemail_search::meaning::MeaningOptions {
                group: thelemail_search::compile::Grouping::Thread,
                exclude: Some(exact.id),
                vector: &vector,
                epoch: store::scan_epoch(&conn, model_id()).unwrap().unwrap(),
                capacity: thelemail_search::meaning::MATRIX_CAPACITY,
            },
        )
        .unwrap();
    let ids: Vec<String> = engine
        .page(&conn, summary.id, 0)
        .unwrap()
        .into_iter()
        .map(|r| r.group.best.source_id)
        .collect();
    assert_eq!(ids.last().map(String::as_str), Some(B));
    assert!(ids[..2].contains(&A.to_owned()) && ids[..2].contains(&C.to_owned()));
}
