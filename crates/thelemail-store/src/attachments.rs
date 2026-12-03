use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db::StoreError;

pub const BLOB_CACHE_BYTES: i64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRef {
    pub id: String,
    pub ordinal: i64,
    pub pointer_path: String,
    pub pointer_size: i64,
    pub pointer_sha256: Option<String>,
    pub key_fingerprint: Option<String>,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentHeader {
    pub filename: String,
    pub content_type: String,
    pub disposition: String,
    pub content_id: Option<String>,
    pub plaintext_size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MirrorAttachment {
    pub id: String,
    pub ordinal: i64,
    pub filename: String,
    pub content_type: String,
    pub disposition: String,
    pub content_id: Option<String>,
    pub plaintext_size: i64,
    pub is_inline: bool,
    pub pointer_path: String,
    pub pointer_size: i64,
    pub pointer_sha256: Option<String>,
    pub key_fingerprint: Option<String>,
    pub header_loaded: bool,
}

pub(crate) fn load(conn: &Connection, rowid: i64) -> Result<Vec<MirrorAttachment>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, ordinal, filename, content_type, disposition, content_id, plaintext_size, \
                is_inline, pointer_path, pointer_size, pointer_sha256, key_fingerprint, \
                header_loaded \
         FROM attachments WHERE message_rowid = ?1 ORDER BY ordinal, id",
    )?;
    let rows = stmt.query_map([rowid], |row| {
        Ok(MirrorAttachment {
            id: row.get(0)?,
            ordinal: row.get(1)?,
            filename: row.get(2)?,
            content_type: row.get(3)?,
            disposition: row.get(4)?,
            content_id: row.get(5)?,
            plaintext_size: row.get(6)?,
            is_inline: row.get::<_, i64>(7)? != 0,
            pointer_path: row.get(8)?,
            pointer_size: row.get(9)?,
            pointer_sha256: row.get(10)?,
            key_fingerprint: row.get(11)?,
            header_loaded: row.get::<_, i64>(12)? != 0,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn message_rowid(conn: &Connection, message_id: &str) -> Result<Option<i64>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT rowid FROM messages WHERE id = ?1 AND deleted = 0",
            [message_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn for_message(
    conn: &Connection,
    message_id: &str,
) -> Result<Option<Vec<MirrorAttachment>>, StoreError> {
    match message_rowid(conn, message_id)? {
        Some(rowid) => load(conn, rowid).map(Some),
        None => Ok(None),
    }
}

pub fn put_refs(
    conn: &Connection,
    message_rowid: i64,
    refs: &[AttachmentRef],
) -> Result<(), StoreError> {
    let keep: Vec<&str> = refs.iter().map(|r| r.id.as_str()).collect();
    let stale: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id FROM attachments WHERE message_rowid = ?1")?;
        let ids = stmt.query_map([message_rowid], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for id in ids {
            let id = id?;
            if !keep.contains(&id.as_str()) {
                out.push(id);
            }
        }
        out
    };
    for id in stale {
        conn.execute("DELETE FROM attachments WHERE id = ?1", [id])?;
    }
    for r in refs {
        conn.execute(
            "INSERT INTO attachments (id, message_rowid, ordinal, is_inline, pointer_path, \
               pointer_size, pointer_sha256, key_fingerprint) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8) \
             ON CONFLICT(id) DO UPDATE SET message_rowid=excluded.message_rowid, \
               ordinal=excluded.ordinal, is_inline=excluded.is_inline, \
               pointer_path=excluded.pointer_path, pointer_size=excluded.pointer_size, \
               pointer_sha256=excluded.pointer_sha256, key_fingerprint=excluded.key_fingerprint",
            params![
                r.id,
                message_rowid,
                r.ordinal,
                r.is_inline as i64,
                r.pointer_path,
                r.pointer_size,
                r.pointer_sha256,
                r.key_fingerprint,
            ],
        )?;
    }
    Ok(())
}

pub fn put_refs_for_message(
    conn: &Connection,
    message_id: &str,
    refs: &[AttachmentRef],
) -> Result<bool, StoreError> {
    match message_rowid(conn, message_id)? {
        Some(rowid) => {
            let tx = conn.unchecked_transaction()?;
            put_refs(&tx, rowid, refs)?;
            tx.commit()?;
            Ok(true)
        }
        None => Ok(false),
    }
}

pub fn set_header(
    conn: &Connection,
    attachment_id: &str,
    header: &AttachmentHeader,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE attachments SET filename = ?2, content_type = ?3, disposition = ?4, \
           content_id = ?5, plaintext_size = ?6, header_loaded = 1 WHERE id = ?1",
        params![
            attachment_id,
            header.filename,
            header.content_type,
            header.disposition,
            header.content_id,
            header.plaintext_size,
        ],
    )?;
    let message: Option<String> = conn
        .query_row(
            "SELECT m.id FROM attachments a JOIN messages m ON m.rowid = a.message_rowid WHERE a.id = ?1",
            [attachment_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(message) = message {
        crate::index::refresh(conn, &message)?;
    }
    Ok(())
}

pub fn cached_bytes(
    conn: &Connection,
    attachment_id: &str,
    now: &str,
) -> Result<Option<Vec<u8>>, StoreError> {
    let bytes: Option<Vec<u8>> = conn
        .query_row(
            "SELECT bytes FROM attachment_blobs WHERE id = ?1",
            [attachment_id],
            |row| row.get(0),
        )
        .optional()?;
    if bytes.is_some() {
        conn.execute(
            "UPDATE attachment_blobs SET last_access = ?2 WHERE id = ?1",
            params![attachment_id, now],
        )?;
    }
    Ok(bytes)
}

pub fn store_bytes(
    conn: &Connection,
    attachment_id: &str,
    bytes: &[u8],
    now: &str,
    cap_bytes: i64,
) -> Result<(), StoreError> {
    let known: i64 = conn.query_row(
        "SELECT count(*) FROM attachments WHERE id = ?1",
        [attachment_id],
        |row| row.get(0),
    )?;
    if known == 0 || bytes.len() as i64 > cap_bytes {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO attachment_blobs (id, bytes, size_bytes, last_access) VALUES (?1,?2,?3,?4) \
         ON CONFLICT(id) DO UPDATE SET bytes=excluded.bytes, size_bytes=excluded.size_bytes, \
           last_access=excluded.last_access",
        params![attachment_id, bytes, bytes.len() as i64, now],
    )?;
    evict(conn, cap_bytes)?;
    Ok(())
}

pub fn evict(conn: &Connection, cap_bytes: i64) -> Result<usize, StoreError> {
    Ok(conn.execute(
        "DELETE FROM attachment_blobs WHERE id IN ( \
           SELECT id FROM ( \
             SELECT id, SUM(size_bytes) OVER ( \
               ORDER BY CAST(last_access AS INTEGER) DESC, rowid DESC \
               ROWS UNBOUNDED PRECEDING) AS running \
             FROM attachment_blobs) \
           WHERE running > ?1)",
        [cap_bytes],
    )?)
}
