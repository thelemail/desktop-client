use rusqlite::{Connection, OptionalExtension, params};
use thelemail_embed::{RECIPE, SourcePart, VECTOR_BYTES};

use crate::share::Listed;
use crate::types::{coverage, dimension, field, kind};

pub const MAX_FAILURES: i64 = 3;

const EPOCH_KEY: &str = "semantic_epoch";
const MODEL_KEY: &str = "semantic_model";
const LIVE_KEY: &str = "semantic_live";
const LIVE_MODEL_KEY: &str = "semantic_live_model";
const UNAVAILABLE_KEY: &str = "semantic_unavailable";
const UNAVAILABLE_REASON_KEY: &str = "semantic_unavailable_reason";
const SEED_BATCH: i64 = 1000;
const LOG_KEEP: i64 = 20_000;

pub mod upload {
    pub const CLEAN: i64 = 0;
    pub const DUE: i64 = 1;
    pub const LOCAL: i64 = 2;
    pub const SEALING: i64 = 3;
}

pub mod index {
    pub const LISTED: i64 = 0;
    pub const HYDRATED: i64 = 1;
    pub const REJECTED: i64 = 2;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanEpoch {
    pub epoch: i64,
    pub current: bool,
    pub rebuilding: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: i64,
    pub content_rev: i64,
    pub body: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRef {
    pub part: i64,
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPassage {
    pub field: i64,
    pub attachment_id: Option<String>,
    pub place: Option<String>,
    pub refs: Vec<LocalRef>,
    pub vector: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorRow {
    pub source: i64,
    pub source_id: String,
    pub content_rev: i64,
    pub rev: i64,
    pub local_rev: i64,
}

const DOCUMENT_REV: &str =
    "coalesce((SELECT d.content_rev FROM search_artifacts d WHERE d.source_id = {id}), 0)";

fn document_rev(id: &str) -> String {
    DOCUMENT_REV.replace("{id}", id)
}

fn server_rev(id: &str) -> String {
    format!(
        "(SELECT max(r) FROM (SELECT content_rev AS r FROM search_artifacts WHERE source_id = {id}
           UNION ALL SELECT content_rev FROM search_held_claims WHERE source_id = {id}
           UNION ALL SELECT content_rev FROM search_vector_index WHERE source_id = {id}))"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorState {
    pub coverage: i64,
    pub reason: Option<String>,
    pub upload: Option<i64>,
    pub rev: i64,
}

fn atomic<T>(conn: &Connection, f: impl FnOnce() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    conn.execute_batch("SAVEPOINT search_passages")?;
    match f() {
        Ok(value) => {
            conn.execute_batch("RELEASE search_passages")?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO search_passages; RELEASE search_passages");
            Err(err)
        }
    }
}

fn meta(conn: &Connection, key: &str) -> rusqlite::Result<Option<i64>> {
    conn.prepare_cached("SELECT value FROM search_meta WHERE key = ?")?
        .query_row([key], |r| r.get(0))
        .optional()
}

fn set_meta(conn: &Connection, key: &str, value: Option<i64>) -> rusqlite::Result<()> {
    match value {
        Some(v) => conn
            .prepare_cached(
                "INSERT INTO search_meta (key, value) VALUES (?, ?)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            )?
            .execute(params![key, v])?,
        None => conn
            .prepare_cached("DELETE FROM search_meta WHERE key = ?")?
            .execute([key])?,
    };
    Ok(())
}

fn waiting() -> String {
    format!("{}, {}", coverage::PENDING, coverage::PROCESSING)
}

fn fields() -> String {
    RECIPE
        .fields
        .iter()
        .map(|f| f.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn touch(conn: &Connection, source: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO search_vector_log (source) VALUES (?)")?
        .execute([source])?;
    let seq = conn.last_insert_rowid();
    if seq % 1024 == 0 {
        conn.prepare_cached("DELETE FROM search_vector_log WHERE seq <= ?")?
            .execute([seq - LOG_KEEP])?;
    }
    Ok(())
}

pub fn log_head(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT coalesce(max(seq), 0) FROM search_vector_log",
        [],
        |r| r.get(0),
    )
}

pub fn changed_since(conn: &Connection, seq: i64) -> rusqlite::Result<Option<(i64, Vec<i64>)>> {
    let low: Option<i64> =
        conn.query_row("SELECT min(seq) FROM search_vector_log", [], |r| r.get(0))?;
    let head = log_head(conn)?;
    if head > seq && low.is_some_and(|low| low > seq + 1) {
        return Ok(None);
    }
    let sources = conn
        .prepare_cached("SELECT DISTINCT source FROM search_vector_log WHERE seq > ?")?
        .query_map([seq], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some((head, sources)))
}

pub fn clear_source(conn: &Connection, source: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM search_passage_refs WHERE source = ?")?
        .execute([source])?;
    conn.prepare_cached("DELETE FROM search_passages WHERE source = ?")?
        .execute([source])?;
    conn.prepare_cached("DELETE FROM search_vector_uploads WHERE source = ?")?
        .execute([source])?;
    conn.prepare_cached("DELETE FROM search_coverage WHERE source = ? AND dimension = ?")?
        .execute(params![source, dimension::SEMANTIC])?;
    touch(conn, source)
}

fn drop_epoch(conn: &Connection, epoch: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM search_passage_refs WHERE epoch = ?", [epoch])?;
    conn.execute("DELETE FROM search_passages WHERE epoch = ?", [epoch])?;
    Ok(())
}

fn keep_only(conn: &Connection, epoch: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM search_passage_refs WHERE epoch != ?", [epoch])?;
    conn.execute("DELETE FROM search_passages WHERE epoch != ?", [epoch])?;
    conn.execute(
        "DELETE FROM search_vector_uploads WHERE epoch != ?",
        [epoch],
    )?;
    conn.execute(
        "DELETE FROM search_vector_index WHERE component_epoch != ?",
        [epoch],
    )?;
    Ok(())
}

pub fn adopt(conn: &Connection, epoch: i64, model: i64) -> rusqlite::Result<bool> {
    atomic(conn, || {
        let target = meta(conn, EPOCH_KEY)?;
        if target == Some(epoch) {
            if meta(conn, MODEL_KEY)? != Some(model) {
                set_meta(conn, MODEL_KEY, Some(model))?;
            }
            return Ok(false);
        }
        if let Some(target) = target
            && Some(target) != meta(conn, LIVE_KEY)?
        {
            drop_epoch(conn, target)?;
        }
        conn.execute_batch("DELETE FROM search_vector_uploads")?;
        conn.execute(
            "DELETE FROM search_coverage WHERE dimension = ?",
            [dimension::SEMANTIC],
        )?;
        set_meta(conn, EPOCH_KEY, Some(epoch))?;
        set_meta(conn, MODEL_KEY, Some(model))?;
        Ok(true)
    })
}

pub fn target(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    meta(conn, EPOCH_KEY)
}

pub fn promote(conn: &Connection) -> rusqlite::Result<bool> {
    atomic(conn, || {
        let Some(target) = meta(conn, EPOCH_KEY)? else {
            return Ok(false);
        };
        if meta(conn, LIVE_KEY)? == Some(target) {
            return Ok(false);
        }
        let busy: Option<i64> = conn
            .query_row(
                &format!(
                    "SELECT 1 FROM search_coverage WHERE dimension = ? AND state IN ({}) LIMIT 1",
                    waiting()
                ),
                [dimension::SEMANTIC],
                |r| r.get(0),
            )
            .optional()?;
        if busy.is_some() {
            return Ok(false);
        }
        keep_only(conn, target)?;
        set_meta(conn, LIVE_KEY, Some(target))?;
        set_meta(conn, LIVE_MODEL_KEY, meta(conn, MODEL_KEY)?)?;
        Ok(true)
    })
}

pub fn scan_epoch(conn: &Connection, model: i64) -> rusqlite::Result<Option<ScanEpoch>> {
    let target = meta(conn, EPOCH_KEY)?;
    let live = meta(conn, LIVE_KEY)?;
    if let Some(live) = live
        && meta(conn, LIVE_MODEL_KEY)? == Some(model)
    {
        return Ok(Some(ScanEpoch {
            epoch: live,
            current: Some(live) == target,
            rebuilding: false,
        }));
    }
    if let Some(target) = target
        && meta(conn, MODEL_KEY)? == Some(model)
    {
        return Ok(Some(ScanEpoch {
            epoch: target,
            current: true,
            rebuilding: true,
        }));
    }
    Ok(None)
}

pub fn clear(conn: &Connection) -> rusqlite::Result<bool> {
    atomic(conn, || {
        let semantic: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM search_coverage WHERE dimension = ? LIMIT 1",
                [dimension::SEMANTIC],
                |r| r.get(0),
            )
            .optional()?;
        let had = meta(conn, EPOCH_KEY)?.is_some()
            || meta(conn, LIVE_KEY)?.is_some()
            || semantic.is_some();
        if !had {
            return Ok(false);
        }
        conn.execute_batch(
            "DELETE FROM search_passage_refs;
             DELETE FROM search_passages;
             DELETE FROM search_vector_uploads;",
        )?;
        conn.execute(
            "DELETE FROM search_coverage WHERE dimension = ?",
            [dimension::SEMANTIC],
        )?;
        for key in [EPOCH_KEY, MODEL_KEY, LIVE_KEY, LIVE_MODEL_KEY] {
            set_meta(conn, key, None)?;
        }
        touch(conn, 0)?;
        Ok(true)
    })
}

pub fn unavailable(conn: &Connection) -> rusqlite::Result<Option<(i64, i64)>> {
    let Some(at) = meta(conn, UNAVAILABLE_KEY)? else {
        return Ok(None);
    };
    Ok(Some((at, meta(conn, UNAVAILABLE_REASON_KEY)?.unwrap_or(0))))
}

pub fn set_unavailable(conn: &Connection, at: Option<(i64, i64)>) -> rusqlite::Result<()> {
    set_meta(conn, UNAVAILABLE_KEY, at.map(|a| a.0))?;
    set_meta(conn, UNAVAILABLE_REASON_KEY, at.map(|a| a.1))
}

pub fn seed(conn: &Connection) -> rusqlite::Result<usize> {
    atomic(conn, || {
        let mut total = 0;
        loop {
            let added = conn
                .prepare_cached(
                    "INSERT INTO search_coverage (source, dimension, state)
                     SELECT b.source, ?1, ?2 FROM search_coverage b
                     WHERE b.dimension = ?3 AND NOT EXISTS (
                       SELECT 1 FROM search_coverage x WHERE x.source = b.source AND x.dimension = ?1)
                     LIMIT ?4",
                )?
                .execute(params![
                    dimension::SEMANTIC,
                    coverage::PENDING,
                    dimension::BODY,
                    SEED_BATCH
                ])?;
            total += added;
            if (added as i64) < SEED_BATCH {
                return Ok(total);
            }
        }
    })
}

pub fn pending(conn: &Connection, limit: usize) -> rusqlite::Result<Vec<Pending>> {
    let epoch = meta(conn, EPOCH_KEY)?.unwrap_or(-1);
    let w = waiting();
    conn.prepare_cached(&format!(
        "SELECT s.id, s.content_rev, b.state FROM search_coverage c
         JOIN search_sources s ON s.id = c.source
         JOIN search_coverage b ON b.source = c.source AND b.dimension = ?1
         LEFT JOIN search_coverage a ON a.source = c.source AND a.dimension = ?2
         WHERE c.dimension = ?3 AND c.state = ?4 AND b.state NOT IN ({w})
           AND (a.state IS NULL OR a.state NOT IN ({w}))
           AND NOT EXISTS (SELECT 1 FROM search_vector_index v
             WHERE s.kind = ?5 AND v.source_id = s.source_id AND v.content_rev >= {listed}
               AND v.component_epoch = ?6 AND v.state = 0)
         ORDER BY s.date DESC, s.id DESC
         LIMIT ?7",
        listed = document_rev("s.source_id")
    ))?
    .query_map(
        params![
            dimension::BODY,
            dimension::ATTACHMENT_TEXT,
            dimension::SEMANTIC,
            coverage::PENDING,
            kind::MESSAGE,
            epoch,
            limit as i64
        ],
        |r| {
            Ok(Pending {
                id: r.get(0)?,
                content_rev: r.get(1)?,
                body: r.get(2)?,
            })
        },
    )?
    .collect()
}

pub fn input(
    conn: &Connection,
    source: i64,
) -> rusqlite::Result<(Option<String>, Vec<SourcePart>)> {
    let subject: Option<String> = conn
        .prepare_cached(
            "SELECT text FROM search_parts WHERE source = ? AND field = ? ORDER BY id LIMIT 1",
        )?
        .query_row(params![source, field::SUBJECT], |r| r.get(0))
        .optional()?;
    let parts = conn
        .prepare_cached(&format!(
            "SELECT id, field, text, attachment_id, place FROM search_parts
             WHERE source = ? AND field IN ({}) ORDER BY id",
            fields()
        ))?
        .query_map([source], |r| {
            Ok(SourcePart {
                ordinal: r.get(0)?,
                field: r.get::<_, i64>(1)? as u8,
                text: r.get(2)?,
                attachment_id: r.get(3)?,
                place: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok((subject, parts))
}

fn current(conn: &Connection, source: i64, content_rev: i64) -> rusqlite::Result<bool> {
    let rev: Option<i64> = conn
        .prepare_cached("SELECT content_rev FROM search_sources WHERE id = ?")?
        .query_row([source], |r| r.get(0))
        .optional()?;
    let state: Option<i64> = conn
        .prepare_cached("SELECT state FROM search_coverage WHERE source = ? AND dimension = ?")?
        .query_row(params![source, dimension::SEMANTIC], |r| r.get(0))
        .optional()?;
    Ok(rev == Some(content_rev) && state == Some(coverage::PENDING))
}

pub fn put(
    conn: &Connection,
    source: i64,
    content_rev: i64,
    epoch: i64,
    passages: &[LocalPassage],
    hydrated_rev: Option<i64>,
) -> rusqlite::Result<bool> {
    atomic(conn, || {
        if meta(conn, EPOCH_KEY)? != Some(epoch) || !current(conn, source, content_rev)? {
            return Ok(false);
        }
        conn.prepare_cached("DELETE FROM search_passage_refs WHERE epoch = ? AND source = ?")?
            .execute(params![epoch, source])?;
        conn.prepare_cached("DELETE FROM search_passages WHERE epoch = ? AND source = ?")?
            .execute(params![epoch, source])?;
        for (ordinal, p) in passages.iter().enumerate() {
            if p.vector.len() != VECTOR_BYTES {
                return Err(rusqlite::Error::InvalidParameterName("vector".to_owned()));
            }
            conn.prepare_cached(
                "INSERT INTO search_passages (epoch, source, ordinal, field, attachment_id, place, vector)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(params![
                epoch,
                source,
                ordinal as i64,
                p.field,
                p.attachment_id,
                p.place,
                p.vector
            ])?;
            for r in &p.refs {
                conn.prepare_cached(
                    "INSERT OR IGNORE INTO search_passage_refs (epoch, source, ordinal, part, start, end)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )?
                .execute(params![epoch, source, ordinal as i64, r.part, r.start, r.end])?;
            }
        }
        conn.prepare_cached(
            "UPDATE search_coverage SET state = ?, failures = 0, reason = NULL WHERE source = ? AND dimension = ?",
        )?
        .execute(params![coverage::COMPLETE, source, dimension::SEMANTIC])?;
        let message: Option<i64> = conn
            .prepare_cached("SELECT kind FROM search_sources WHERE id = ?")?
            .query_row([source], |r| r.get(0))
            .optional()?;
        if message == Some(kind::MESSAGE) {
            let state = if hydrated_rev.is_none() {
                upload::DUE
            } else {
                upload::CLEAN
            };
            conn.prepare_cached(
                "INSERT INTO search_vector_uploads (source, epoch, state, rev, upload_at) VALUES (?, ?, ?, ?, 0)
                 ON CONFLICT (source) DO UPDATE SET epoch = excluded.epoch, state = excluded.state,
                   rev = max(rev, excluded.rev), upload_at = 0",
            )?
            .execute(params![source, epoch, state, hydrated_rev.unwrap_or(0)])?;
        }
        touch(conn, source)?;
        Ok(true)
    })
}

pub fn mark(
    conn: &Connection,
    source: i64,
    content_rev: i64,
    state: i64,
    reason: Option<&str>,
) -> rusqlite::Result<bool> {
    atomic(conn, || {
        if !current(conn, source, content_rev)? {
            return Ok(false);
        }
        conn.prepare_cached(
            "UPDATE search_coverage SET state = ?, reason = coalesce(?, reason) WHERE source = ? AND dimension = ?",
        )?
        .execute(params![state, reason, source, dimension::SEMANTIC])?;
        Ok(true)
    })
}

pub fn begin(conn: &Connection, source: i64, content_rev: i64) -> rusqlite::Result<Option<i64>> {
    atomic(conn, || {
        if !current(conn, source, content_rev)? {
            return Ok(None);
        }
        conn.prepare_cached(
            "UPDATE search_coverage SET failures = failures + 1 WHERE source = ? AND dimension = ?",
        )?
        .execute(params![source, dimension::SEMANTIC])?;
        conn.prepare_cached(
            "SELECT failures FROM search_coverage WHERE source = ? AND dimension = ?",
        )?
        .query_row(params![source, dimension::SEMANTIC], |r| r.get(0))
        .map(Some)
    })
}

pub fn refund(conn: &Connection, source: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_coverage SET failures = max(failures - 1, 0)
         WHERE source = ? AND dimension = ? AND state = ?",
    )?
    .execute(params![source, dimension::SEMANTIC, coverage::PENDING])?;
    Ok(())
}

pub fn note(conn: &Connection, source: i64, reason: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_coverage SET reason = ? WHERE source = ? AND dimension = ?",
    )?
    .execute(params![reason, source, dimension::SEMANTIC])?;
    Ok(())
}

pub fn retry_failed(conn: &Connection) -> rusqlite::Result<usize> {
    conn.prepare_cached(
        "UPDATE search_coverage SET state = ?1, failures = 0, reason = NULL
         WHERE dimension = ?2 AND (state = ?3 OR (state = ?1 AND (failures > 0 OR reason IS NOT NULL)))",
    )?
    .execute(params![
        coverage::PENDING,
        dimension::SEMANTIC,
        coverage::FAILED
    ])
}

pub fn count(conn: &Connection, epoch: Option<i64>) -> rusqlite::Result<i64> {
    match epoch {
        Some(e) => conn.query_row(
            "SELECT count(*) FROM search_passages WHERE epoch = ?",
            [e],
            |r| r.get(0),
        ),
        None => conn.query_row("SELECT count(*) FROM search_passages", [], |r| r.get(0)),
    }
}

pub fn list_vectors(conn: &Connection, items: &[Listed]) -> rusqlite::Result<()> {
    for i in items {
        conn.prepare_cached(
            "INSERT INTO search_vector_index (source_id, content_rev, component_epoch, extraction_rev, seq, state)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (source_id, component_epoch) DO UPDATE SET
               content_rev = excluded.content_rev, extraction_rev = excluded.extraction_rev,
               seq = excluded.seq, state = excluded.state
             WHERE excluded.seq > search_vector_index.seq",
        )?
        .execute(params![
            i.source_id,
            i.content_rev,
            i.component_epoch,
            i.extraction_rev,
            i.seq,
            index::LISTED
        ])?;
        conn.prepare_cached(&format!(
            "UPDATE search_vector_uploads SET rev = max(rev, ?1) WHERE epoch = ?2 AND ?3 >= {current} AND source = (
               SELECT id FROM search_sources WHERE kind = ?4 AND source_id = ?5)",
            current = document_rev("?5")
        ))?
        .execute(params![
            i.extraction_rev,
            i.component_epoch,
            i.content_rev,
            kind::MESSAGE,
            i.source_id
        ])?;
    }
    Ok(())
}

fn vector_rows(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> rusqlite::Result<Vec<VectorRow>> {
    conn.prepare_cached(sql)?
        .query_map(values, |r| {
            Ok(VectorRow {
                source: r.get(0)?,
                source_id: r.get(1)?,
                content_rev: r.get(2)?,
                rev: r.get(3)?,
                local_rev: r.get(4)?,
            })
        })?
        .collect()
}

pub fn to_hydrate(conn: &Connection, epoch: i64, limit: usize) -> rusqlite::Result<Vec<VectorRow>> {
    let w = waiting();
    vector_rows(
        conn,
        &format!(
            "SELECT s.id, v.source_id, v.content_rev, v.extraction_rev, s.content_rev FROM search_vector_index v
             JOIN search_sources s ON s.kind = ?1 AND s.source_id = v.source_id AND v.content_rev >= {listed}
             JOIN search_coverage c ON c.source = s.id AND c.dimension = ?2 AND c.state = ?3
             JOIN search_coverage b ON b.source = s.id AND b.dimension = ?4 AND b.state NOT IN ({w})
             LEFT JOIN search_coverage a ON a.source = s.id AND a.dimension = ?5
             WHERE v.component_epoch = ?6 AND v.state = 0 AND (a.state IS NULL OR a.state NOT IN ({w}))
             ORDER BY s.date DESC, s.id DESC LIMIT ?7",
            listed = document_rev("v.source_id")
        ),
        params![
            kind::MESSAGE,
            dimension::SEMANTIC,
            coverage::PENDING,
            dimension::BODY,
            dimension::ATTACHMENT_TEXT,
            epoch,
            limit as i64
        ],
    )
}

pub fn unhydrated(conn: &Connection, epoch: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        &format!(
            "SELECT count(*) FROM search_vector_index v
         JOIN search_sources s ON s.kind = ?1 AND s.source_id = v.source_id AND v.content_rev >= {listed}
         JOIN search_coverage c ON c.source = s.id AND c.dimension = ?2 AND c.state = ?3
         WHERE v.component_epoch = ?4 AND v.state = 0",
            listed = document_rev("v.source_id")
        ),
        params![kind::MESSAGE, dimension::SEMANTIC, coverage::PENDING, epoch],
        |r| r.get(0),
    )
}

pub fn mark_vectors(
    conn: &Connection,
    source_id: &str,
    epoch: i64,
    state: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_vector_index SET state = ? WHERE source_id = ? AND component_epoch = ?",
    )?
    .execute(params![state, source_id, epoch])?;
    Ok(())
}

pub fn drop_vectors(conn: &Connection, source_id: &str, epoch: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "DELETE FROM search_vector_index WHERE source_id = ? AND component_epoch = ?",
    )?
    .execute(params![source_id, epoch])?;
    Ok(())
}

pub fn to_upload(
    conn: &Connection,
    epoch: i64,
    limit: usize,
    now: i64,
) -> rusqlite::Result<Vec<VectorRow>> {
    vector_rows(
        conn,
        &format!(
            "SELECT source, source_id, server, rev, local FROM (
               SELECT u.source, s.source_id, {server} AS server, u.rev, s.content_rev AS local, s.date, s.id
               FROM search_vector_uploads u
               JOIN search_sources s ON s.id = u.source
               WHERE u.state = ?1 AND u.epoch = ?2 AND u.upload_at <= ?3 AND s.kind = ?4)
             WHERE server > 0
             ORDER BY date DESC, id DESC LIMIT ?5",
            server = server_rev("s.source_id")
        ),
        params![upload::DUE, epoch, now, kind::MESSAGE, limit as i64],
    )
}

pub fn claim_uploads(conn: &Connection, rows: &[VectorRow]) -> rusqlite::Result<()> {
    for r in rows {
        conn.prepare_cached(
            "UPDATE search_vector_uploads SET state = ? WHERE source = ? AND state = ?",
        )?
        .execute(params![upload::SEALING, r.source, upload::DUE])?;
    }
    Ok(())
}

pub fn recover_uploads(conn: &Connection) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE search_vector_uploads SET state = ? WHERE state = ?")?
        .execute(params![upload::DUE, upload::SEALING])?;
    Ok(())
}

pub fn uploaded(conn: &Connection, source: i64, rev: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_vector_uploads SET rev = max(rev, ?), state = ?, upload_at = 0
         WHERE source = ? AND state = ?",
    )?
    .execute(params![rev, upload::CLEAN, source, upload::SEALING])?;
    Ok(())
}

pub fn settle_upload(conn: &Connection, source: i64, state: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_vector_uploads SET state = ?, upload_at = 0 WHERE source = ? AND state = ?",
    )?
    .execute(params![state, source, upload::SEALING])?;
    Ok(())
}

pub fn defer_upload(conn: &Connection, source: i64, until: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_vector_uploads SET state = ?, upload_at = ? WHERE source = ? AND state IN (?, ?)",
    )?
    .execute(params![
        upload::DUE,
        until,
        source,
        upload::DUE,
        upload::SEALING
    ])?;
    Ok(())
}

pub fn next_upload(conn: &Connection, epoch: i64, now: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(upload_at) FROM search_vector_uploads WHERE state = ? AND epoch = ? AND upload_at > ?",
        params![upload::DUE, epoch, now],
        |r| r.get(0),
    )
}

pub fn hold_upload(conn: &Connection, source_id: &str, content_rev: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(&format!(
        "UPDATE search_vector_uploads SET state = ?1, upload_at = 0 WHERE state = ?2 AND ?7 >= {current} AND source = (
           SELECT s.id FROM search_sources s
           JOIN search_coverage c ON c.source = s.id AND c.dimension = ?3 AND c.state = ?4
           WHERE s.kind = ?5 AND s.source_id = ?6)",
        current = document_rev("?6")
    ))?
    .execute(params![
        upload::DUE,
        upload::CLEAN,
        dimension::SEMANTIC,
        coverage::COMPLETE,
        kind::MESSAGE,
        source_id,
        content_rev
    ])?;
    Ok(())
}

pub fn fail_vectors(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    reason: &str,
) -> rusqlite::Result<()> {
    conn.prepare_cached(&format!(
        "UPDATE search_coverage SET state = ?1, reason = ?2 WHERE dimension = ?3 AND state = ?4 AND ?7 >= {current} AND source = (
           SELECT id FROM search_sources WHERE kind = ?5 AND source_id = ?6)",
        current = document_rev("?6")
    ))?
    .execute(params![
        coverage::FAILED,
        reason,
        dimension::SEMANTIC,
        coverage::PENDING,
        kind::MESSAGE,
        source_id,
        content_rev
    ])?;
    Ok(())
}

pub fn vector_state(conn: &Connection, source_id: &str) -> rusqlite::Result<Option<VectorState>> {
    conn.prepare_cached(
        "SELECT c.state, c.reason, u.state, u.rev FROM search_sources s
         JOIN search_coverage c ON c.source = s.id AND c.dimension = ?
         LEFT JOIN search_vector_uploads u ON u.source = s.id
         WHERE s.kind = ? AND s.source_id = ?",
    )?
    .query_row(
        params![dimension::SEMANTIC, kind::MESSAGE, source_id],
        |r| {
            Ok(VectorState {
                coverage: r.get(0)?,
                reason: r.get(1)?,
                upload: r.get(2)?,
                rev: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
            })
        },
    )
    .optional()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub total: i64,
    pub done: i64,
    pub waiting: i64,
    pub failed: i64,
    pub limited: i64,
}

pub fn counts(conn: &Connection) -> rusqlite::Result<Counts> {
    let mut out = Counts::default();
    let mut stmt = conn.prepare_cached(
        "SELECT state, count(*) FROM search_coverage WHERE dimension = ? GROUP BY state",
    )?;
    let mut rows = stmt.query([dimension::SEMANTIC])?;
    while let Some(row) = rows.next()? {
        let (state, n): (i64, i64) = (row.get(0)?, row.get(1)?);
        out.total += n;
        match state {
            coverage::COMPLETE => out.done += n,
            coverage::PENDING | coverage::PROCESSING => out.waiting += n,
            coverage::RESOURCE_LIMITED => out.limited += n,
            coverage::DELETED => out.total -= n,
            _ => out.failed += n,
        }
    }
    Ok(out)
}
