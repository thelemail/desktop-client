use rusqlite::{Connection, OptionalExtension, params};

use crate::artifact::DOCUMENT_EPOCH;

pub mod state {
    pub const LISTED: i64 = 0;
    pub const HYDRATED: i64 = 1;
    pub const REJECTED: i64 = 2;
    pub const DUE: i64 = 3;
    pub const UPLOADED: i64 = 4;
    pub const LOCAL: i64 = 5;
    pub const FAILED: i64 = 6;
}

pub mod claim {
    pub const DOCUMENT: i64 = 1;
    pub const VECTORS: i64 = 2;
    pub const OCR: i64 = 3;
}

const AFTER_SEQ: &str = "artifacts_after_seq";
const COMPLETE: &str = "artifacts_complete";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub source_id: String,
    pub content_rev: i64,
    pub component_epoch: i64,
    pub extraction_rev: i64,
    pub seq: i64,
    pub length: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub after_seq: i64,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub source_id: String,
    pub content_rev: i64,
    pub component_epoch: i64,
    pub extraction_rev: i64,
    pub length: i64,
    pub state: i64,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: i64,
    pub source_id: String,
    pub content_rev: i64,
    pub claim_id: String,
    pub expires_at: i64,
}

fn meta(conn: &Connection, key: &str) -> rusqlite::Result<i64> {
    Ok(conn
        .prepare_cached("SELECT value FROM search_meta WHERE key = ?")?
        .query_row([key], |r| r.get(0))
        .optional()?
        .unwrap_or(0))
}

fn set_meta(conn: &Connection, key: &str, value: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO search_meta (key, value) VALUES (?, ?)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )?
    .execute(params![key, value])?;
    Ok(())
}

pub fn cursor(conn: &Connection) -> rusqlite::Result<Cursor> {
    Ok(Cursor {
        after_seq: meta(conn, AFTER_SEQ)?,
        complete: meta(conn, COMPLETE)? != 0,
    })
}

pub fn save_cursor(conn: &Connection, c: Cursor) -> rusqlite::Result<()> {
    set_meta(conn, AFTER_SEQ, c.after_seq)?;
    set_meta(conn, COMPLETE, i64::from(c.complete))
}

pub fn list(conn: &Connection, items: &[Listed]) -> rusqlite::Result<()> {
    for i in items {
        let fresh = if i.component_epoch == DOCUMENT_EPOCH {
            state::LISTED
        } else {
            state::REJECTED
        };
        conn.prepare_cached(
            "INSERT INTO search_artifacts (source_id, content_rev, component_epoch, extraction_rev, seq, length, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (source_id) DO UPDATE SET
               state = CASE
                 WHEN search_artifacts.state IN (?8, ?9)
                   AND search_artifacts.content_rev = excluded.content_rev
                   AND search_artifacts.extraction_rev >= excluded.extraction_rev
                   AND excluded.state = ?10
                 THEN search_artifacts.state ELSE excluded.state END,
               content_rev = excluded.content_rev,
               component_epoch = excluded.component_epoch,
               extraction_rev = max(excluded.extraction_rev, CASE
                 WHEN search_artifacts.content_rev = excluded.content_rev
                 THEN search_artifacts.extraction_rev ELSE 0 END),
               seq = excluded.seq,
               length = excluded.length,
               reason = NULL,
               upload_at = 0
             WHERE excluded.seq > search_artifacts.seq
               AND excluded.content_rev >= search_artifacts.content_rev",
        )?
        .execute(params![
            i.source_id,
            i.content_rev,
            i.component_epoch,
            i.extraction_rev,
            i.seq,
            i.length,
            fresh,
            state::HYDRATED,
            state::UPLOADED,
            state::LISTED,
        ])?;
    }
    Ok(())
}

pub fn get(conn: &Connection, source_id: &str) -> rusqlite::Result<Option<Artifact>> {
    conn.prepare_cached(
        "SELECT source_id, content_rev, component_epoch, extraction_rev, length, state, reason
         FROM search_artifacts WHERE source_id = ?",
    )?
    .query_row([source_id], |r| {
        Ok(Artifact {
            source_id: r.get(0)?,
            content_rev: r.get(1)?,
            component_epoch: r.get(2)?,
            extraction_rev: r.get(3)?,
            length: r.get(4)?,
            state: r.get(5)?,
            reason: r.get(6)?,
        })
    })
    .optional()
}

pub fn is_hydrated(conn: &Connection, source_id: &str) -> rusqlite::Result<bool> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM search_artifacts WHERE source_id = ? AND state = ?")?
        .query_row(params![source_id, state::HYDRATED], |_| Ok(()))
        .optional()?
        .is_some())
}

pub fn mark(
    conn: &Connection,
    source_id: &str,
    state: i64,
    reason: Option<&str>,
) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE search_artifacts SET state = ?, reason = ? WHERE source_id = ?")?
        .execute(params![state, reason, source_id])?;
    Ok(())
}

pub fn hydrated(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    extraction_rev: i64,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_artifacts SET state = ?, extraction_rev = max(extraction_rev, ?), reason = NULL
         WHERE source_id = ? AND content_rev = ?",
    )?
    .execute(params![state::HYDRATED, extraction_rev, source_id, content_rev])?;
    Ok(())
}

pub fn forget(conn: &Connection, source_id: &str) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM search_artifacts WHERE source_id = ?")?
        .execute([source_id])?;
    Ok(())
}

pub fn set(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    state: i64,
    reason: Option<&str>,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "INSERT INTO search_artifacts (source_id, content_rev, component_epoch, state, reason)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (source_id) DO UPDATE SET
           extraction_rev = CASE WHEN search_artifacts.content_rev = excluded.content_rev
             THEN search_artifacts.extraction_rev ELSE 0 END,
           content_rev = excluded.content_rev,
           component_epoch = excluded.component_epoch,
           state = excluded.state,
           reason = excluded.reason,
           upload_at = 0
         WHERE excluded.content_rev >= search_artifacts.content_rev",
    )?
    .execute(params![
        source_id,
        content_rev,
        DOCUMENT_EPOCH,
        state,
        reason
    ])?;
    Ok(())
}

pub fn redo(conn: &Connection, source_id: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_artifacts SET state = ?, upload_at = 0 WHERE source_id = ? AND state IN (?, ?)",
    )?
    .execute(params![
        state::DUE,
        source_id,
        state::HYDRATED,
        state::UPLOADED
    ])?;
    Ok(())
}

pub fn due(conn: &Connection, now: i64, limit: usize) -> rusqlite::Result<Vec<Artifact>> {
    conn.prepare_cached(
        "SELECT a.source_id, a.content_rev, a.component_epoch, a.extraction_rev, a.length, a.state, a.reason
         FROM search_artifacts a
         LEFT JOIN search_sources s ON s.kind = 1 AND s.source_id = a.source_id
         WHERE a.state = ? AND a.upload_at <= ?
         ORDER BY s.date DESC, a.source_id LIMIT ?",
    )?
    .query_map(params![state::DUE, now, limit as i64], |r| {
        Ok(Artifact {
            source_id: r.get(0)?,
            content_rev: r.get(1)?,
            component_epoch: r.get(2)?,
            extraction_rev: r.get(3)?,
            length: r.get(4)?,
            state: r.get(5)?,
            reason: r.get(6)?,
        })
    })?
    .collect()
}

pub fn next_upload(conn: &Connection, now: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(upload_at) FROM search_artifacts WHERE state = ? AND upload_at > ?",
        params![state::DUE, now],
        |r| r.get(0),
    )
}

pub fn uploaded(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    extraction_rev: i64,
    seq: Option<i64>,
) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_artifacts SET state = ?, extraction_rev = max(extraction_rev, ?),
           seq = max(seq, coalesce(?, 0)), reason = NULL, upload_at = 0
         WHERE source_id = ? AND content_rev = ?",
    )?
    .execute(params![
        state::UPLOADED,
        extraction_rev,
        seq,
        source_id,
        content_rev
    ])?;
    Ok(())
}

pub fn defer(conn: &Connection, source_id: &str, at: i64) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_artifacts SET upload_at = ? WHERE source_id = ? AND state = ?",
    )?
    .execute(params![at, source_id, state::DUE])?;
    Ok(())
}

pub fn count(conn: &Connection, state: i64) -> rusqlite::Result<i64> {
    conn.prepare_cached("SELECT count(*) FROM search_artifacts WHERE state = ?")?
        .query_row([state], |r| r.get(0))
}

pub fn hold(
    conn: &Connection,
    claim_id: &str,
    expires_at: i64,
    items: &[(i64, String, i64)],
) -> rusqlite::Result<()> {
    for (kind, source_id, content_rev) in items {
        conn.prepare_cached(
            "INSERT INTO search_held_claims (kind, source_id, content_rev, claim_id, expires_at)
             VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (kind, source_id) DO UPDATE SET
               content_rev = excluded.content_rev, claim_id = excluded.claim_id, expires_at = excluded.expires_at",
        )?
        .execute(params![kind, source_id, content_rev, claim_id, expires_at])?;
    }
    Ok(())
}

pub fn held(conn: &Connection) -> rusqlite::Result<Vec<Held>> {
    conn.prepare_cached(
        "SELECT kind, source_id, content_rev, claim_id, expires_at FROM search_held_claims
         ORDER BY claim_id, kind, source_id",
    )?
    .query_map([], |r| {
        Ok(Held {
            kind: r.get(0)?,
            source_id: r.get(1)?,
            content_rev: r.get(2)?,
            claim_id: r.get(3)?,
            expires_at: r.get(4)?,
        })
    })?
    .collect()
}

pub fn release_held(conn: &Connection, rows: &[Held]) -> rusqlite::Result<()> {
    for r in rows {
        conn.prepare_cached(
            "DELETE FROM search_held_claims WHERE kind = ? AND source_id = ? AND claim_id = ?",
        )?
        .execute(params![r.kind, r.source_id, r.claim_id])?;
    }
    Ok(())
}

pub fn expire(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    conn.prepare_cached("DELETE FROM search_held_claims WHERE expires_at <= ?")?
        .execute([now])
}

pub fn extend(conn: &Connection, claim_id: &str, expires_at: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("UPDATE search_held_claims SET expires_at = ? WHERE claim_id = ?")?
        .execute(params![expires_at, claim_id])?;
    Ok(())
}

pub fn drop_claim(conn: &Connection, claim_id: &str) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM search_held_claims WHERE claim_id = ?")?
        .execute([claim_id])?;
    Ok(())
}

pub fn clear_held(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM search_held_claims")
}
