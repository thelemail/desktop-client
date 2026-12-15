use rusqlite::{Connection, OptionalExtension, params};

use crate::types::{SourceKey, coverage, dimension, kind};
use crate::writer;

pub const MAX_FAILURES: i64 = 3;
pub const FILE_EXTRACTOR_EPOCH: i64 = 1;
pub const OCR_EPOCH: i64 = 1;
pub const OCR_PACK: &str = "tessdata_fast-65727574";
pub const OCR_LANGS: [&str; 5] = ["eng", "por", "rus", "fra", "deu"];
pub const ORPHANS: [&str; 6] = [
    "unqueued",
    "gone",
    "held",
    "revision",
    "unextracted",
    "rows",
];

const SEVERITY: [i64; 9] = [
    coverage::PENDING,
    coverage::PROCESSING,
    coverage::LOCKED,
    coverage::FAILED,
    coverage::TIMEOUT,
    coverage::PASSWORD_REQUIRED,
    coverage::RESOURCE_LIMITED,
    coverage::PARTIAL,
    coverage::UNSUPPORTED,
];
const RETRYABLE: &str = "(5, 11, 6)";

pub fn rollup(states: &[i64]) -> Option<i64> {
    if states.is_empty() {
        return None;
    }
    for state in SEVERITY {
        if states.contains(&state) {
            return Some(if state == coverage::PROCESSING {
                coverage::PENDING
            } else {
                state
            });
        }
    }
    Some(coverage::COMPLETE)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queued {
    pub attachment_id: String,
    pub filename: String,
    pub mime: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub source_id: String,
    pub attachment_id: String,
    pub content_rev: i64,
    pub filename: String,
    pub mime: String,
    pub attempts: i64,
    pub failures: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    pub source_id: String,
    pub cause: &'static str,
}

pub fn queue(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    items: &[Queued],
) -> rusqlite::Result<()> {
    let keep: Vec<&str> = items.iter().map(|i| i.attachment_id.as_str()).collect();
    let current: Vec<String> = conn
        .prepare_cached("SELECT attachment_id FROM search_attachment_queue WHERE source_id = ?")?
        .query_map([source_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in current.iter().filter(|id| !keep.contains(&id.as_str())) {
        conn.prepare_cached(
            "DELETE FROM search_attachment_queue WHERE source_id = ? AND attachment_id = ?",
        )?
        .execute(params![source_id, id])?;
    }
    for item in items {
        conn.prepare_cached(
            "INSERT INTO search_attachment_queue (source_id, attachment_id, content_rev, filename, mime)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (source_id, attachment_id) DO UPDATE SET
               content_rev = excluded.content_rev, filename = excluded.filename, mime = excluded.mime",
        )?
        .execute(params![source_id, item.attachment_id, content_rev, item.filename, item.mime])?;
    }
    Ok(())
}

pub fn adopt(
    conn: &Connection,
    source_id: &str,
    attachment_id: &str,
    state: i64,
    epoch: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(&format!(
        "UPDATE search_attachment_queue SET state = ?, epoch = ?, reason = NULL, attempts = 0, failures = 0, next_at = 0, lease_until = 0
         {}",
        row_where()
    ))?
    .execute(params![state, epoch, source_id, attachment_id])?;
    Ok(())
}

pub fn adopt_ocr(
    conn: &Connection,
    source_id: &str,
    ocr: &crate::artifact::OcrState,
) -> rusqlite::Result<()> {
    let settled = crate::artifact::SETTLED_OCR.contains(&ocr.state);
    conn.prepare_cached(&format!(
        "UPDATE search_attachment_queue SET ocr_state = ?, ocr_epoch = ?, ocr_pack = ?, ocr_confidence = ?, ocr_low = ?,
           ocr_from = ?, ocr_to = ?, ocr_attempts = 0, ocr_next_at = 0, ocr_lease_until = 0
         {}",
        row_where()
    ))?
    .execute(params![
        if settled { ocr.state } else { coverage::PENDING },
        if settled { ocr.epoch } else { 0 },
        settled.then_some(ocr.pack.as_str()),
        if settled { ocr.confidence } else { 0 },
        i64::from(settled && ocr.low),
        if settled { ocr.from } else { 0 },
        if settled { ocr.to } else { 0 },
        source_id,
        ocr.attachment_id
    ])?;
    Ok(())
}

pub fn ocr_states(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(
        "SELECT ocr_state FROM search_attachment_queue
         WHERE source_id = ? AND content_rev = ? AND ocr_state IS NOT NULL",
    )?
    .query_map(params![source_id, content_rev], |r| r.get(0))?
    .collect()
}

pub fn states(conn: &Connection, source_id: &str, content_rev: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(
        "SELECT CASE WHEN state = ?3 AND ocr_state = ?4 THEN ?4 ELSE state END
         FROM search_attachment_queue WHERE source_id = ?1 AND content_rev = ?2",
    )?
    .query_map(
        params![
            source_id,
            content_rev,
            coverage::UNSUPPORTED,
            coverage::COMPLETE
        ],
        |r| r.get(0),
    )?
    .collect()
}

pub fn refresh_coverage(conn: &Connection, source_id: &str) -> rusqlite::Result<()> {
    let key = SourceKey::message(source_id);
    let Some(existing) = writer::find(conn, &key)? else {
        return Ok(());
    };
    match rollup(&states(conn, source_id, existing.content_rev)?) {
        Some(state) => {
            writer::set_coverage(conn, &key, dimension::ATTACHMENT_TEXT, state)?;
        }
        None => writer::clear_coverage(conn, &key, dimension::ATTACHMENT_TEXT)?,
    }
    match rollup(&ocr_states(conn, source_id, existing.content_rev)?) {
        Some(state) => {
            writer::set_coverage(conn, &key, dimension::OCR, state)?;
        }
        None => writer::clear_coverage(conn, &key, dimension::OCR)?,
    }
    Ok(())
}

pub fn due(conn: &Connection, now: i64, limit: usize) -> rusqlite::Result<Vec<Due>> {
    conn.prepare_cached(
        "SELECT q.source_id, q.attachment_id, q.content_rev, q.filename, q.mime, q.attempts, q.failures
         FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.state = ? AND q.next_at <= ?
         ORDER BY s.date DESC, q.source_id, q.attachment_id LIMIT ?",
    )?
    .query_map(params![kind::MESSAGE, coverage::PENDING, now, limit as i64], |r| {
        Ok(Due {
            source_id: r.get(0)?,
            attachment_id: r.get(1)?,
            content_rev: r.get(2)?,
            filename: r.get(3)?,
            mime: r.get(4)?,
            attempts: r.get(5)?,
            failures: r.get(6)?,
        })
    })?
    .collect()
}

pub fn next_wake(conn: &Connection, now: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(q.next_at) FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.state = ? AND q.next_at > ?",
        params![kind::MESSAGE, coverage::PENDING, now],
        |r| r.get(0),
    )
}

fn row_where() -> &'static str {
    "WHERE source_id = ? AND attachment_id = ?"
}

pub fn begin(conn: &Connection, due: &Due, lease_until: i64) -> rusqlite::Result<bool> {
    let changed = conn
        .prepare_cached(&format!(
            "UPDATE search_attachment_queue SET state = ?, attempts = attempts + 1, failures = failures + 1, lease_until = ?
             {} AND state = ?",
            row_where()
        ))?
        .execute(params![
            coverage::PROCESSING,
            lease_until,
            due.source_id,
            due.attachment_id,
            coverage::PENDING
        ])?;
    Ok(changed == 1)
}

pub fn settle(
    conn: &Connection,
    due: &Due,
    state: i64,
    reason: Option<&str>,
    parts: &[(String, String)],
) -> rusqlite::Result<()> {
    conn.execute_batch("SAVEPOINT attachment_settle")?;
    let result = (|| {
        if state != coverage::PENDING {
            writer::put_attachment_text(
                conn,
                &SourceKey::message(&due.source_id),
                &due.attachment_id,
                parts,
            )?;
            crate::share::redo(conn, &due.source_id)?;
        }
        conn.prepare_cached(&format!(
            "UPDATE search_attachment_queue SET state = ?, reason = ?, epoch = ?, attempts = 0, failures = 0, next_at = 0, lease_until = 0
             {}",
            row_where()
        ))?
        .execute(params![
            state,
            reason,
            FILE_EXTRACTOR_EPOCH,
            due.source_id,
            due.attachment_id,
        ])?;
        refresh_coverage(conn, &due.source_id)
    })();
    match result {
        Ok(()) => conn.execute_batch("RELEASE attachment_settle"),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO attachment_settle; RELEASE attachment_settle");
            Err(err)
        }
    }
}

pub fn refund(conn: &Connection, due: &Due, next_at: i64, reason: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(&format!(
        "UPDATE search_attachment_queue SET state = ?, failures = max(failures - 1, 0), next_at = ?, reason = ?, lease_until = 0
         {}",
        row_where()
    ))?
    .execute(params![
        coverage::PENDING,
        next_at,
        reason,
        due.source_id,
        due.attachment_id,
    ])?;
    Ok(())
}

pub fn strike(
    conn: &Connection,
    due: &Due,
    next_at: i64,
    reason: &str,
    settled: i64,
) -> rusqlite::Result<bool> {
    let failures: i64 = conn
        .prepare_cached(&format!(
            "SELECT failures FROM search_attachment_queue {}",
            row_where()
        ))?
        .query_row(params![due.source_id, due.attachment_id], |r| r.get(0))
        .optional()?
        .unwrap_or(MAX_FAILURES);
    if failures >= MAX_FAILURES {
        settle(conn, due, settled, Some(reason), &[])?;
        return Ok(true);
    }
    conn.prepare_cached(&format!(
        "UPDATE search_attachment_queue SET state = ?, next_at = ?, reason = ?, lease_until = 0 {}",
        row_where()
    ))?
    .execute(params![
        coverage::PENDING,
        next_at,
        reason,
        due.source_id,
        due.attachment_id,
    ])?;
    Ok(false)
}

pub fn reclaim(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    let stale: Vec<Due> = conn
        .prepare_cached(
            "SELECT source_id, attachment_id, content_rev, filename, mime, attempts, failures
             FROM search_attachment_queue WHERE state = ? AND lease_until < ?",
        )?
        .query_map(params![coverage::PROCESSING, now], |r| {
            Ok(Due {
                source_id: r.get(0)?,
                attachment_id: r.get(1)?,
                content_rev: r.get(2)?,
                filename: r.get(3)?,
                mime: r.get(4)?,
                attempts: r.get(5)?,
                failures: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    for due in &stale {
        strike(conn, due, 0, "lease", coverage::FAILED)?;
    }
    Ok(stale.len())
}

fn sources_with(conn: &Connection, sql: &str) -> rusqlite::Result<Vec<String>> {
    conn.prepare(sql)?.query_map([], |r| r.get(0))?.collect()
}

pub fn retry(conn: &Connection) -> rusqlite::Result<usize> {
    let touched = sources_with(
        conn,
        &format!(
            "SELECT DISTINCT source_id FROM search_attachment_queue
             WHERE state IN {RETRYABLE} OR (state = 0 AND (next_at > 0 OR failures > 0))"
        ),
    )?;
    conn.execute_batch(&format!(
        "UPDATE search_attachment_queue SET state = 0, next_at = 0, attempts = 0, failures = 0, reason = NULL
         WHERE state IN {RETRYABLE} OR (state = 0 AND (next_at > 0 OR failures > 0))"
    ))?;
    for source in &touched {
        refresh_coverage(conn, source)?;
    }
    Ok(touched.len())
}

pub fn retry_epoch(conn: &Connection) -> rusqlite::Result<usize> {
    let sql_where = format!(
        "state NOT IN ({}, {}, {}) AND epoch < {FILE_EXTRACTOR_EPOCH}",
        coverage::PENDING,
        coverage::PROCESSING,
        coverage::COMPLETE
    );
    let touched = sources_with(
        conn,
        &format!("SELECT DISTINCT source_id FROM search_attachment_queue WHERE {sql_where}"),
    )?;
    conn.execute_batch(&format!(
        "UPDATE search_attachment_queue SET state = 0, next_at = 0, attempts = 0, failures = 0 WHERE {sql_where}"
    ))?;
    for source in &touched {
        refresh_coverage(conn, source)?;
    }
    Ok(touched.len())
}

pub fn orphans(conn: &Connection, limit: usize) -> rusqlite::Result<Vec<Orphan>> {
    conn.prepare_cached(
        "SELECT s.source_id,
                EXISTS (SELECT 1 FROM search_attachment_queue q WHERE q.source_id = s.source_id)
         FROM search_coverage c
         JOIN search_sources s ON s.id = c.source
         WHERE s.kind = ? AND c.dimension = ? AND c.state IN (?, ?)
           AND NOT EXISTS (
             SELECT 1 FROM search_attachment_queue q
             WHERE q.source_id = s.source_id AND q.content_rev = s.content_rev AND q.state IN (?, ?))
         LIMIT ?",
    )?
    .query_map(
        params![
            kind::MESSAGE,
            dimension::ATTACHMENT_TEXT,
            coverage::PENDING,
            coverage::PROCESSING,
            coverage::PENDING,
            coverage::PROCESSING,
            limit as i64
        ],
        |r| {
            let any: bool = r.get(1)?;
            Ok(Orphan {
                source_id: r.get(0)?,
                cause: if any { "revision" } else { "rows" },
            })
        },
    )?
    .collect()
}

pub fn repaired(conn: &Connection, cause: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO search_meta (key, value) VALUES (?, 1)
         ON CONFLICT (key) DO UPDATE SET value = value + 1",
    )?
    .execute([format!("orphan_{cause}")])?;
    Ok(())
}

pub fn tallies(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut out = Vec::new();
    for cause in ORPHANS {
        let n: Option<i64> = conn
            .prepare_cached("SELECT value FROM search_meta WHERE key = ?")?
            .query_row([format!("orphan_{cause}")], |r| r.get(0))
            .optional()?;
        if let Some(n) = n {
            out.push((cause.to_owned(), n));
        }
    }
    Ok(out)
}

pub fn fail_text(conn: &Connection, source_id: &str) -> rusqlite::Result<()> {
    writer::set_coverage(
        conn,
        &SourceKey::message(source_id),
        dimension::ATTACHMENT_TEXT,
        coverage::FAILED,
    )?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrDue {
    pub source_id: String,
    pub attachment_id: String,
    pub content_rev: i64,
    pub filename: String,
    pub mime: String,
    pub from: i64,
    pub langs: Option<String>,
    pub attempts: i64,
    pub slice: i64,
    pub ms: i64,
}

const OCR_IMAGE_MIME: &str = "('image/png', 'image/jpeg', 'image/pjpeg', 'image/webp', 'image/bmp', 'image/x-ms-bmp', 'image/gif')";
const OCR_IMAGE_EXT: [&str; 8] = ["png", "jpg", "jpeg", "jpe", "webp", "bmp", "dib", "gif"];

fn ext_match(column: &str, exts: &[&str]) -> String {
    exts.iter()
        .map(|e| format!("lower({column}) LIKE '%.{e}'"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

pub fn ocr_candidate(
    conn: &Connection,
    source_id: &str,
    attachment_id: &str,
    content_rev: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_attachment_queue SET ocr_state = ?, ocr_next_at = 0
         WHERE source_id = ? AND attachment_id = ? AND content_rev = ? AND ocr_state IS NULL",
    )?
    .execute(params![
        coverage::PENDING,
        source_id,
        attachment_id,
        content_rev
    ])?;
    refresh_coverage(conn, source_id)
}

pub fn ocr_backfill(conn: &Connection) -> rusqlite::Result<usize> {
    let changed = conn.prepare_cached(&format!(
        "UPDATE search_attachment_queue SET ocr_state = {pending}, ocr_next_at = 0 WHERE ocr_state IS NULL AND (
           (state = {unsupported} AND (lower(mime) IN {OCR_IMAGE_MIME} OR {images}))
           OR (state IN ({complete}, {partial}) AND (lower(mime) = 'application/pdf' OR {pdf})
             AND NOT EXISTS (SELECT 1 FROM search_parts p JOIN search_sources s ON s.id = p.source
               WHERE s.kind = {message} AND s.source_id = search_attachment_queue.source_id
                 AND p.field = {field} AND p.attachment_id = search_attachment_queue.attachment_id)))",
        pending = coverage::PENDING,
        unsupported = coverage::UNSUPPORTED,
        complete = coverage::COMPLETE,
        partial = coverage::PARTIAL,
        images = ext_match("filename", &OCR_IMAGE_EXT),
        pdf = ext_match("filename", &["pdf"]),
        message = kind::MESSAGE,
        field = crate::types::field::ATTACHMENT_TEXT,
    ))?
    .execute([])?;
    if changed > 0 {
        let touched = sources_with(
            conn,
            &format!(
                "SELECT DISTINCT source_id FROM search_attachment_queue WHERE ocr_state = {} AND ocr_to = 0",
                coverage::PENDING
            ),
        )?;
        for source in &touched {
            refresh_coverage(conn, source)?;
        }
    }
    Ok(changed)
}

pub fn ocr_due(
    conn: &Connection,
    now: i64,
    limit: usize,
    gated: bool,
) -> rusqlite::Result<Vec<OcrDue>> {
    let gate = if gated {
        format!(
            " AND (q.ocr_local = 1
               OR EXISTS (SELECT 1 FROM search_artifacts a WHERE a.source_id = q.source_id AND a.state = {local})
               OR EXISTS (SELECT 1 FROM search_held_claims h WHERE h.kind = {ocr} AND h.source_id = q.source_id AND h.content_rev = q.content_rev))",
            local = crate::share::state::LOCAL,
            ocr = crate::share::claim::OCR,
        )
    } else {
        String::new()
    };
    conn.prepare(&format!(
        "SELECT q.source_id, q.attachment_id, q.content_rev, q.filename, q.mime,
                CASE WHEN q.ocr_to > 0 THEN q.ocr_to + 1 ELSE 1 END, q.ocr_langs, q.ocr_attempts, q.ocr_slice, q.ocr_ms
         FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.ocr_state = ? AND q.state NOT IN (?, ?) AND q.ocr_next_at <= ?{gate}
         ORDER BY s.date DESC, q.source_id, q.attachment_id LIMIT ?"
    ))?
    .query_map(
        params![
            kind::MESSAGE,
            coverage::PENDING,
            coverage::PENDING,
            coverage::PROCESSING,
            now,
            limit as i64
        ],
        |r| {
            Ok(OcrDue {
                source_id: r.get(0)?,
                attachment_id: r.get(1)?,
                content_rev: r.get(2)?,
                filename: r.get(3)?,
                mime: r.get(4)?,
                from: r.get(5)?,
                langs: r.get(6)?,
                attempts: r.get(7)?,
                slice: r.get(8)?,
                ms: r.get(9)?,
            })
        },
    )?
    .collect()
}

pub fn wake_ocr(conn: &Connection, source_id: &str, content_rev: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_attachment_queue SET ocr_next_at = 0 WHERE source_id = ? AND content_rev = ? AND ocr_state = 0",
    )?
    .execute(params![source_id, content_rev])?;
    Ok(())
}

pub fn ocr_next_wake(conn: &Connection, now: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(q.ocr_next_at) FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.ocr_state = ? AND q.ocr_next_at > ?",
        params![kind::MESSAGE, coverage::PENDING, now],
        |r| r.get(0),
    )
}

fn ocr_where() -> &'static str {
    "WHERE source_id = ? AND attachment_id = ? AND content_rev = ? AND ocr_state = 0"
}

pub fn ocr_page(
    conn: &Connection,
    due: &OcrDue,
    page: i64,
    confidence: Option<i64>,
    ms: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_attachment_queue SET
           ocr_from = 1, ocr_to = max(ocr_to, ?1),
           ocr_confidence = CASE WHEN ?2 IS NULL THEN ocr_confidence ELSE (ocr_confidence * ocr_pages + ?2) / (ocr_pages + 1) END,
           ocr_pages = ocr_pages + CASE WHEN ?2 IS NULL THEN 0 ELSE 1 END,
           ocr_slice = ocr_slice + CASE WHEN ?2 IS NULL THEN 0 ELSE 1 END,
           ocr_ms = ocr_ms + ?3, ocr_attempts = 0, ocr_next_at = 0
         WHERE source_id = ?4 AND attachment_id = ?5 AND content_rev = ?6 AND ocr_state = 0",
    )?
    .execute(params![
        page,
        confidence,
        ms.max(0),
        due.source_id,
        due.attachment_id,
        due.content_rev
    ])?;
    Ok(())
}

pub fn ocred(conn: &Connection, due: &OcrDue, state: i64, low_below: i64) -> rusqlite::Result<()> {
    conn.execute_batch("SAVEPOINT ocr_settle")?;
    let result = (|| {
        conn.prepare_cached(&format!(
            "UPDATE search_attachment_queue SET ocr_state = ?, ocr_epoch = ?, ocr_pack = ?,
               ocr_low = CASE WHEN ocr_pages > 0 AND ocr_confidence < ? THEN 1 ELSE 0 END,
               ocr_from = CASE WHEN ocr_to > 0 THEN ocr_from ELSE 1 END, ocr_to = max(ocr_to, 1),
               ocr_attempts = 0, ocr_next_at = 0, ocr_local = 0
             {}",
            ocr_where()
        ))?
        .execute(params![
            state,
            OCR_EPOCH,
            OCR_PACK,
            low_below,
            due.source_id,
            due.attachment_id,
            due.content_rev
        ])?;
        crate::share::redo(conn, &due.source_id)?;
        refresh_coverage(conn, &due.source_id)
    })();
    match result {
        Ok(()) => conn.execute_batch("RELEASE ocr_settle"),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO ocr_settle; RELEASE ocr_settle");
            Err(err)
        }
    }
}

pub fn defer_ocr(conn: &Connection, due: &OcrDue, until: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_attachment_queue SET ocr_next_at = ?, ocr_attempts = ocr_attempts + 1
         WHERE source_id = ? AND attachment_id = ? AND content_rev = ?",
    )?
    .execute(params![
        until,
        due.source_id,
        due.attachment_id,
        due.content_rev
    ])?;
    Ok(())
}

pub fn continue_ocr(conn: &Connection) -> rusqlite::Result<usize> {
    let touched = sources_with(
        conn,
        &format!(
            "SELECT DISTINCT source_id FROM search_attachment_queue WHERE ocr_state = {}",
            coverage::PARTIAL
        ),
    )?;
    conn.prepare_cached(
        "UPDATE search_attachment_queue SET ocr_state = ?, ocr_next_at = 0, ocr_attempts = 0, ocr_slice = 0, ocr_ms = 0, ocr_local = 1
         WHERE ocr_state = ?",
    )?
    .execute(params![coverage::PENDING, coverage::PARTIAL])?;
    for source in &touched {
        refresh_coverage(conn, source)?;
    }
    Ok(touched.len())
}

pub fn narrow_ocr(
    conn: &Connection,
    source_id: &str,
    attachment_id: &str,
    langs: Option<&str>,
) -> rusqlite::Result<bool> {
    let changed = conn
        .prepare_cached(
            "UPDATE search_attachment_queue SET ocr_langs = ?, ocr_state = ?, ocr_from = 0, ocr_to = 0, ocr_pages = 0,
               ocr_confidence = 0, ocr_slice = 0, ocr_ms = 0, ocr_next_at = 0, ocr_attempts = 0, ocr_local = 1
             WHERE source_id = ? AND attachment_id = ? AND ocr_state IS NOT NULL
               AND content_rev = (SELECT content_rev FROM search_sources WHERE kind = ? AND source_id = ?)",
        )?
        .execute(params![
            langs,
            coverage::PENDING,
            source_id,
            attachment_id,
            kind::MESSAGE,
            source_id
        ])?;
    if changed == 0 {
        return Ok(false);
    }
    writer::clear_ocr_text(conn, &SourceKey::message(source_id), attachment_id)?;
    refresh_coverage(conn, source_id)?;
    Ok(true)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrScan {
    pub state: i64,
    pub langs: Option<String>,
}

pub fn ocr_target(
    conn: &Connection,
    source_id: &str,
    attachment_id: &str,
    filename: Option<&str>,
    nth: i64,
) -> rusqlite::Result<Option<String>> {
    let exact: Option<String> = conn
        .prepare_cached(
            "SELECT attachment_id FROM search_attachment_queue WHERE source_id = ? AND attachment_id = ?",
        )?
        .query_row(params![source_id, attachment_id], |r| r.get(0))
        .optional()?;
    if exact.is_some() {
        return Ok(exact);
    }
    let Some(filename) = filename.filter(|f| !f.is_empty()) else {
        return Ok(None);
    };
    conn.prepare_cached(
        "SELECT q.attachment_id FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.source_id = ? AND q.attachment_id LIKE 'mime:%' AND q.filename = ?
         ORDER BY CAST(substr(q.attachment_id, 6) AS INTEGER) LIMIT 1 OFFSET ?",
    )?
    .query_row(params![kind::MESSAGE, source_id, filename, nth], |r| r.get(0))
    .optional()
}

pub fn ocr_scan(
    conn: &Connection,
    source_id: &str,
    attachment_id: &str,
) -> rusqlite::Result<Option<OcrScan>> {
    conn.prepare_cached(
        "SELECT q.ocr_state, q.ocr_langs FROM search_attachment_queue q
         JOIN search_sources s ON s.kind = ? AND s.source_id = q.source_id AND s.content_rev = q.content_rev
         WHERE q.source_id = ? AND q.attachment_id = ? AND q.ocr_state IS NOT NULL",
    )?
    .query_row(params![kind::MESSAGE, source_id, attachment_id], |r| {
        Ok(OcrScan {
            state: r.get(0)?,
            langs: r.get(1)?,
        })
    })
    .optional()
}

pub fn ocr_partial(conn: &Connection) -> rusqlite::Result<i64> {
    conn.prepare_cached("SELECT count(*) FROM search_attachment_queue WHERE ocr_state = ?")?
        .query_row([coverage::PARTIAL], |r| r.get(0))
}

pub fn ocr_pending(conn: &Connection, source_id: &str, content_rev: i64) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM search_attachment_queue WHERE source_id = ? AND content_rev = ?
           AND (state IN (?, ?) OR ocr_state = ?))",
    )?
    .query_row(
        params![
            source_id,
            content_rev,
            coverage::PENDING,
            coverage::PROCESSING,
            coverage::PENDING
        ],
        |r| r.get(0),
    )
}

pub fn coverage_counts(conn: &Connection) -> rusqlite::Result<Vec<(i64, i64, i64)>> {
    conn.prepare_cached(
        "SELECT c.dimension, c.state, count(*) FROM search_coverage c
         JOIN search_sources s ON s.id = c.source
         WHERE s.kind = ? GROUP BY c.dimension, c.state",
    )?
    .query_map([kind::MESSAGE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
    .collect()
}
