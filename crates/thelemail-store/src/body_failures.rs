use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

pub const MAX_FAILURES: i64 = 3;

pub fn strike(conn: &Connection, message_id: &str, reason: &str) -> Result<i64, StoreError> {
    conn.prepare_cached(
        "INSERT INTO body_failures (rowid, failures, reason)
           SELECT rowid, 1, ?2 FROM messages WHERE id = ?1
         ON CONFLICT (rowid) DO UPDATE SET failures = failures + 1, reason = excluded.reason",
    )?
    .execute(params![message_id, reason])?;
    let failures = failures(conn, message_id)?.map_or(0, |(n, _)| n);
    crate::index::refresh(conn, message_id)?;
    Ok(failures)
}

pub fn failures(conn: &Connection, message_id: &str) -> Result<Option<(i64, String)>, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT f.failures, f.reason FROM body_failures f
               JOIN messages m ON m.rowid = f.rowid WHERE m.id = ?1",
        )?
        .query_row([message_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?)
}

pub fn failed(conn: &Connection, rowid: i64) -> Result<Option<String>, StoreError> {
    Ok(conn
        .prepare_cached("SELECT reason FROM body_failures WHERE rowid = ?1 AND failures >= ?2")?
        .query_row(params![rowid, MAX_FAILURES], |r| r.get(0))
        .optional()?)
}

pub fn awaited(conn: &Connection, message_id: &str) -> Result<bool, StoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM messages m
               LEFT JOIN bodies b ON b.rowid = m.rowid
               LEFT JOIN body_failures f ON f.rowid = m.rowid
              WHERE m.id = ?1 AND m.deleted = 0 AND b.rowid IS NULL
                AND coalesce(f.failures, 0) < ?2)",
        )?
        .query_row(params![message_id, MAX_FAILURES], |r| r.get(0))?)
}

pub fn settled(conn: &Connection, rowid: i64) -> Result<(), StoreError> {
    conn.prepare_cached("DELETE FROM body_failures WHERE rowid = ?1")?
        .execute([rowid])?;
    Ok(())
}

pub fn retry_all(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let ids: Vec<String> = conn
        .prepare(
            "SELECT m.id FROM body_failures f JOIN messages m ON m.rowid = f.rowid
               WHERE f.failures >= ?1",
        )?
        .query_map([MAX_FAILURES], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    conn.execute("DELETE FROM body_failures", [])?;
    for id in &ids {
        crate::index::forget(conn, id)?;
        crate::index::refresh(conn, id)?;
    }
    Ok(ids)
}
