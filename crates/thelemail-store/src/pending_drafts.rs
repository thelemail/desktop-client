use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDraft {
    pub draft_id: String,
    pub doc: String,
    pub files: Option<String>,
    pub changed: bool,
    pub revision: i64,
    pub updated_at: i64,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PendingDraft> {
    Ok(PendingDraft {
        draft_id: r.get(0)?,
        doc: r.get(1)?,
        files: r.get(2)?,
        changed: r.get::<_, i64>(3)? != 0,
        revision: r.get(4)?,
        updated_at: r.get(5)?,
    })
}

const COLUMNS: &str = "draft_id, doc, files, changed, revision, updated_at";

pub fn put(conn: &Connection, draft: &PendingDraft) -> Result<bool, StoreError> {
    let written = conn.execute(
        "INSERT INTO pending_drafts (draft_id, doc, files, changed, revision, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(draft_id) DO UPDATE SET
           doc = excluded.doc,
           files = excluded.files,
           changed = excluded.changed,
           revision = excluded.revision,
           updated_at = excluded.updated_at
         WHERE excluded.revision > pending_drafts.revision",
        params![
            draft.draft_id,
            draft.doc,
            draft.files,
            i64::from(draft.changed),
            draft.revision,
            draft.updated_at
        ],
    )?;
    Ok(written > 0)
}

pub fn get(conn: &Connection, draft_id: &str) -> Result<Option<PendingDraft>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM pending_drafts WHERE draft_id = ?1"),
            params![draft_id],
            row,
        )
        .optional()?)
}

pub fn all(conn: &Connection) -> Result<Vec<PendingDraft>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM pending_drafts ORDER BY updated_at DESC, draft_id"
    ))?;
    let rows = stmt.query_map([], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn settle(conn: &Connection, draft_id: &str, revision: i64) -> Result<bool, StoreError> {
    let removed = conn.execute(
        "DELETE FROM pending_drafts WHERE draft_id = ?1 AND revision <= ?2",
        params![draft_id, revision],
    )?;
    Ok(removed > 0)
}

pub fn remove(conn: &Connection, draft_id: &str) -> Result<(), StoreError> {
    conn.execute(
        "DELETE FROM pending_drafts WHERE draft_id = ?1",
        params![draft_id],
    )?;
    Ok(())
}
