use std::path::{Path, PathBuf};

use rusqlite::Connection;
use thelemail_search::schema::{Prepared, prepare};
use zeroize::Zeroizing;

use crate::db::{StoreError, is_valid_account_id};

pub const SCHEMA: &str = "search";

const DROP_ON_MESSAGE_GONE: &str = "
CREATE TEMP TRIGGER IF NOT EXISTS search_message_ad AFTER DELETE ON main.messages BEGIN
  DELETE FROM search.search_parts_fts WHERE rowid IN (
    SELECT p.id FROM search.search_parts p JOIN search.search_sources s ON s.id = p.source
    WHERE s.kind = 1 AND s.source_id = old.id);
  DELETE FROM search.search_literals_fts WHERE rowid IN (
    SELECT l.id FROM search.search_literals l JOIN search.search_sources s ON s.id = l.source
    WHERE s.kind = 1 AND s.source_id = old.id);
  DELETE FROM search.search_sources WHERE kind = 1 AND source_id = old.id;
  DELETE FROM search.search_attachment_queue WHERE source_id = old.id;
  DELETE FROM search.search_artifacts WHERE source_id = old.id;
END;
CREATE TEMP TRIGGER IF NOT EXISTS search_message_tombstone AFTER UPDATE OF deleted ON main.messages
WHEN new.deleted = 1 AND old.deleted = 0 BEGIN
  DELETE FROM search.search_parts_fts WHERE rowid IN (
    SELECT p.id FROM search.search_parts p JOIN search.search_sources s ON s.id = p.source
    WHERE s.kind = 1 AND s.source_id = old.id);
  DELETE FROM search.search_literals_fts WHERE rowid IN (
    SELECT l.id FROM search.search_literals l JOIN search.search_sources s ON s.id = l.source
    WHERE s.kind = 1 AND s.source_id = old.id);
  DELETE FROM search.search_sources WHERE kind = 1 AND source_id = old.id;
  DELETE FROM search.search_attachment_queue WHERE source_id = old.id;
  DELETE FROM search.search_artifacts WHERE source_id = old.id;
END;
";

const DROP_TRIGGERS: &str = "
DROP TRIGGER IF EXISTS temp.search_message_ad;
DROP TRIGGER IF EXISTS temp.search_message_tombstone;
";

pub fn search_dir(root: &Path, account_id: &str) -> Result<PathBuf, StoreError> {
    if !is_valid_account_id(account_id) {
        return Err(StoreError::InvalidAccountId);
    }
    let accounts = root.join("accounts");
    let dir = accounts.join(account_id).join("search");
    if !dir.starts_with(&accounts) {
        return Err(StoreError::PathEscapesRoot);
    }
    Ok(dir)
}

pub fn search_db_path(
    root: &Path,
    account_id: &str,
    generation_id: &str,
) -> Result<PathBuf, StoreError> {
    if !is_valid_account_id(generation_id) {
        return Err(StoreError::InvalidGenerationId);
    }
    Ok(search_dir(root, account_id)?.join(format!("{generation_id}.db")))
}

pub fn remove_other_generations(dir: &Path, keep_generation: &str) -> Result<usize, StoreError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err.into()),
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(stem) = name.to_str().and_then(|n| n.split('.').next()) else {
            continue;
        };
        if stem == keep_generation || !is_valid_account_id(stem) {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn key_literal(key: &[u8; 32]) -> Zeroizing<String> {
    Zeroizing::new(format!("x'{}'", hex::encode(key)))
}

fn remove_db(path: &Path) -> std::io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::remove_file(PathBuf::from(file)) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn looks_like_plaintext(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 16];
    file.read_exact(&mut head).is_ok() && head.starts_with(b"SQLite format 3")
}

fn open_standalone(path: &Path, key: &[u8; 32]) -> Result<(Connection, Prepared), StoreError> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "key", key_literal(key).as_str())?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
        r.get::<_, i64>(0)
    })?;
    let cipher: Option<String> = conn
        .pragma_query_value(None, "cipher_version", |r| r.get(0))
        .ok();
    if cipher.is_none_or(|v| v.trim().is_empty()) {
        return Err(StoreError::CipherInactive);
    }
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "secure_delete", "ON")?;
    let prepared = prepare(&conn)?;
    Ok((conn, prepared))
}

fn create(path: &Path, key: &[u8; 32]) -> Result<Prepared, StoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if looks_like_plaintext(path) {
        remove_db(path)?;
    }
    match open_standalone(path, key) {
        Ok((_, Prepared::Incompatible)) | Err(StoreError::Sqlite(_)) => {
            remove_db(path)?;
            let (_, prepared) = open_standalone(path, key)?;
            Ok(prepared)
        }
        Ok((_, prepared)) => Ok(prepared),
        Err(err) => Err(err),
    }
}

pub fn is_attached(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT 1 FROM pragma_database_list WHERE name = ?1",
        [SCHEMA],
        |_| Ok(()),
    )
    .is_ok()
}

pub fn attach(conn: &Connection, path: &Path, key: &[u8; 32]) -> Result<bool, StoreError> {
    if is_attached(conn) {
        detach(conn)?;
    }
    thelemail_search::schema::forget_views(conn)?;
    let fresh = create(path, key)? == Prepared::Fresh;
    let path_text = path.to_str().ok_or(StoreError::PathEscapesRoot)?;
    conn.execute(
        "ATTACH DATABASE ?1 AS search KEY ?2",
        rusqlite::params![path_text, key_literal(key).as_str()],
    )?;
    conn.execute_batch(DROP_ON_MESSAGE_GONE)?;
    if fresh {
        conn.execute_batch(
            "INSERT OR IGNORE INTO search_dirty (id) SELECT id FROM messages WHERE deleted = 0",
        )?;
    } else {
        conn.execute_batch(
            "INSERT OR IGNORE INTO search_dirty (id)
               SELECT s.source_id FROM search.search_sources s
               WHERE s.kind = 1 AND NOT EXISTS (
                 SELECT 1 FROM messages m WHERE m.id = s.source_id AND m.deleted = 0)",
        )?;
    }
    Ok(fresh)
}

pub fn detach(conn: &Connection) -> Result<(), StoreError> {
    if !is_attached(conn) {
        return Ok(());
    }
    conn.execute_batch(DROP_TRIGGERS)?;
    thelemail_search::schema::forget_views(conn)?;
    conn.execute_batch("DETACH DATABASE search")?;
    Ok(())
}

pub fn mark_dirty(conn: &Connection, id: &str) -> Result<(), StoreError> {
    conn.prepare_cached("INSERT OR IGNORE INTO search_dirty (id) VALUES (?1)")?
        .execute([id])?;
    Ok(())
}

pub fn dirty_count(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row("SELECT count(*) FROM search_dirty", [], |r| r.get(0))?)
}

pub fn drain_dirty(conn: &Connection, limit: usize) -> Result<usize, StoreError> {
    if !is_attached(conn) {
        return Ok(0);
    }
    let ids: Vec<String> = conn
        .prepare_cached("SELECT id FROM search_dirty ORDER BY rowid LIMIT ?1")?
        .query_map([limit as i64], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let tx = conn.unchecked_transaction()?;
    for id in &ids {
        crate::index::refresh(&tx, id)?;
        tx.prepare_cached("DELETE FROM search_dirty WHERE id = ?1")?
            .execute([id])?;
    }
    tx.commit()?;
    Ok(ids.len())
}
