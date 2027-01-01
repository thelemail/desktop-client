use rusqlite::{Connection, OptionalExtension, params};
use thelemail_search::passages;
use thelemail_search::share::{self, Artifact, Held, claim, state};
use thelemail_search::types::{coverage, dimension, kind};

use crate::db::StoreError;

const REASON_MAX: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settlement {
    Done,
    Released,
    Failed(String),
    NeedsBody,
    Uploading,
}

pub fn reason_code(raw: Option<&str>, fallback: &str) -> String {
    match raw {
        Some(r)
            if !r.is_empty()
                && r.len() <= REASON_MAX
                && r.as_bytes()[0].is_ascii_lowercase()
                && r.bytes().all(|b| b.is_ascii_alphabetic()) =>
        {
            r.to_owned()
        }
        _ => fallback.to_owned(),
    }
}

const COMPLETE_BODY: &str = "EXISTS (SELECT 1 FROM search_sources s
    JOIN search_coverage c ON c.source = s.id AND c.dimension = 2 AND c.state = 2
    WHERE s.kind = 1 AND s.source_id = m.id)";

pub fn settle_listed(conn: &Connection) -> Result<usize, StoreError> {
    Ok(conn.execute(
        &format!(
            "UPDATE search_artifacts SET state = ?1 WHERE state = ?2 AND source_id IN (
               SELECT m.id FROM messages m WHERE m.deleted = 0 AND {COMPLETE_BODY})"
        ),
        params![state::UPLOADED, state::LISTED],
    )?)
}

pub fn to_hydrate(
    conn: &Connection,
    limit: usize,
    max_bytes: i64,
) -> Result<Vec<Artifact>, StoreError> {
    let rows: Vec<Artifact> = conn
        .prepare_cached(
            "SELECT a.source_id, a.content_rev, a.component_epoch, a.extraction_rev, a.length, a.state, a.reason
             FROM search_artifacts a JOIN messages m ON m.id = a.source_id AND m.deleted = 0
             WHERE a.state = ?1
             ORDER BY m.stored_at DESC, m.rowid DESC LIMIT ?2",
        )?
        .query_map(params![state::LISTED, limit as i64], |r| {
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
        .collect::<rusqlite::Result<_>>()?;
    let mut bytes = 0i64;
    let mut out = Vec::new();
    for row in rows {
        if !out.is_empty() && bytes + row.length > max_bytes {
            break;
        }
        bytes += row.length;
        out.push(row);
    }
    Ok(out)
}

pub fn unhydrated(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row(
        "SELECT count(*) FROM search_artifacts a JOIN messages m ON m.id = a.source_id AND m.deleted = 0
         WHERE a.state = ?1",
        [state::LISTED],
        |r| r.get(0),
    )?)
}

pub fn waiting(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row(
        &format!(
            "SELECT count(*) FROM messages m WHERE m.deleted = 0
               AND NOT EXISTS (SELECT 1 FROM search_artifacts a WHERE a.source_id = m.id AND a.state IN (?1, ?2))
               AND NOT {COMPLETE_BODY}"
        ),
        params![state::LISTED, state::HYDRATED],
        |r| r.get(0),
    )?)
}

pub fn candidates(conn: &Connection, limit: usize) -> Result<Vec<String>, StoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT m.id FROM messages m
             WHERE m.deleted = 0 AND {COMPLETE_BODY}
               AND NOT EXISTS (SELECT 1 FROM search_artifacts a WHERE a.source_id = m.id AND a.state != ?1)
             ORDER BY m.stored_at DESC, m.rowid DESC LIMIT ?2"
        ))?
        .query_map(params![state::REJECTED, limit as i64], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn ready(conn: &Connection, source_id: &str) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT 1 FROM messages m WHERE m.id = ?1 AND m.deleted = 0 AND {COMPLETE_BODY}"
        ))?
        .query_row([source_id], |_| Ok(()))
        .optional()?
        .is_some())
}

fn body(conn: &Connection, source_id: &str) -> Result<Option<(i64, Option<String>)>, StoreError> {
    let live: Option<i64> = conn
        .prepare_cached("SELECT rowid FROM messages WHERE id = ?1 AND deleted = 0")?
        .query_row([source_id], |r| r.get(0))
        .optional()?;
    let Some(rowid) = live else {
        return Ok(None);
    };
    let state: Option<i64> = conn
        .prepare_cached(
            "SELECT c.state FROM search_sources s JOIN search_coverage c ON c.source = s.id AND c.dimension = ?
             WHERE s.kind = ? AND s.source_id = ?",
        )?
        .query_row(params![dimension::BODY, kind::MESSAGE, source_id], |r| {
            r.get(0)
        })
        .optional()?;
    let reason = crate::body_failures::failed(conn, rowid)?;
    Ok(Some((state.unwrap_or(coverage::PENDING), reason)))
}

fn ocr_settlement(conn: &Connection, held: &Held) -> Result<Settlement, StoreError> {
    let Some((body, _)) = body(conn, &held.source_id)? else {
        return Ok(Settlement::Released);
    };
    let shared = share::get(conn, &held.source_id)?;
    if shared
        .as_ref()
        .is_some_and(|a| a.content_rev > held.content_rev)
    {
        return Ok(Settlement::Released);
    }
    let key = thelemail_search::types::SourceKey::message(&held.source_id);
    let Some(source) = thelemail_search::writer::find(conn, &key)? else {
        return Ok(Settlement::NeedsBody);
    };
    if body == coverage::PENDING || body == coverage::PROCESSING {
        return Ok(Settlement::NeedsBody);
    }
    if body != coverage::COMPLETE {
        return Ok(Settlement::Done);
    }
    if thelemail_search::attachments::ocr_pending(conn, &held.source_id, source.content_rev)? {
        if crate::body_failures::awaited(conn, &held.source_id)? {
            return Ok(Settlement::NeedsBody);
        }
        return Ok(Settlement::Uploading);
    }
    if shared.is_some_and(|a| a.state == state::DUE) {
        return Ok(Settlement::Uploading);
    }
    Ok(Settlement::Done)
}

fn vectors_settlement(conn: &Connection, held: &Held) -> Result<Settlement, StoreError> {
    let live = conn
        .prepare_cached("SELECT 1 FROM messages WHERE id = ?1 AND deleted = 0")?
        .query_row([&held.source_id], |_| Ok(()))
        .optional()?
        .is_some();
    if !live {
        return Ok(Settlement::Released);
    }
    if share::get(conn, &held.source_id)?.is_some_and(|a| a.content_rev > held.content_rev) {
        return Ok(Settlement::Released);
    }
    let Some(v) = passages::vector_state(conn, &held.source_id)? else {
        return Ok(Settlement::Uploading);
    };
    Ok(match v.coverage {
        coverage::PENDING | coverage::PROCESSING => Settlement::Uploading,
        coverage::LOCKED => Settlement::Released,
        coverage::RESOURCE_LIMITED => {
            Settlement::Failed(reason_code(v.reason.as_deref(), "tooLarge"))
        }
        coverage::COMPLETE => match v.upload {
            Some(passages::upload::LOCAL) => Settlement::Failed("tooLarge".to_owned()),
            Some(passages::upload::CLEAN) if v.rev > 0 => Settlement::Done,
            Some(passages::upload::CLEAN) => {
                passages::hold_upload(conn, &held.source_id, held.content_rev)?;
                Settlement::Uploading
            }
            _ => Settlement::Uploading,
        },
        _ => Settlement::Failed(reason_code(v.reason.as_deref(), "failed")),
    })
}

pub fn settlement(conn: &Connection, held: &Held) -> Result<Settlement, StoreError> {
    if held.kind == claim::VECTORS {
        return vectors_settlement(conn, held);
    }
    if held.kind == claim::OCR {
        return ocr_settlement(conn, held);
    }
    if held.kind != claim::DOCUMENT {
        return Ok(Settlement::Released);
    }
    let Some((body, failure)) = body(conn, &held.source_id)? else {
        return Ok(Settlement::Released);
    };
    if let Some(a) = share::get(conn, &held.source_id)? {
        if a.content_rev > held.content_rev {
            return Ok(Settlement::Released);
        }
        if a.content_rev == held.content_rev {
            match a.state {
                state::HYDRATED | state::UPLOADED | state::LISTED => return Ok(Settlement::Done),
                state::LOCAL => {
                    return Ok(Settlement::Failed(reason_code(
                        a.reason.as_deref(),
                        "tooLarge",
                    )));
                }
                state::FAILED => {
                    return Ok(Settlement::Failed(reason_code(
                        a.reason.as_deref(),
                        "failed",
                    )));
                }
                state::DUE => return Ok(Settlement::Uploading),
                _ => {}
            }
        }
    }
    match body {
        coverage::COMPLETE => {
            share::set(conn, &held.source_id, held.content_rev, state::DUE, None)?;
            Ok(Settlement::Uploading)
        }
        coverage::LOCKED => Ok(Settlement::Released),
        coverage::RESOURCE_LIMITED => Ok(Settlement::Failed("tooLarge".to_owned())),
        coverage::FAILED => Ok(Settlement::Failed(reason_code(
            failure.as_deref(),
            "failed",
        ))),
        _ => Ok(Settlement::NeedsBody),
    }
}

pub fn fail(
    conn: &Connection,
    source_id: &str,
    content_rev: i64,
    reason: &str,
) -> Result<bool, StoreError> {
    if ready(conn, source_id)? {
        return Ok(false);
    }
    if conn
        .prepare_cached("SELECT 1 FROM messages WHERE id = ?1 AND deleted = 0")?
        .query_row([source_id], |_| Ok(()))
        .optional()?
        .is_none()
    {
        return Ok(false);
    }
    share::set(conn, source_id, content_rev, state::FAILED, Some(reason))?;
    let key = thelemail_search::types::SourceKey::message(source_id);
    thelemail_search::writer::set_coverage(conn, &key, dimension::BODY, coverage::FAILED)?;
    Ok(true)
}
