use rusqlite::{Connection, params};

use crate::text::trim;

pub const HISTORY_LIMIT: i64 = 30;
pub const HISTORY_MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1000;

fn prune(conn: &Connection, now: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM search_history WHERE at < ?")?
        .execute([now - HISTORY_MAX_AGE_MS])?;
    conn.prepare_cached(
        "DELETE FROM search_history WHERE id NOT IN (SELECT id FROM search_history ORDER BY at DESC, id DESC LIMIT ?)",
    )?
    .execute([HISTORY_LIMIT])?;
    Ok(())
}

pub fn list(conn: &Connection, now: i64) -> rusqlite::Result<Vec<String>> {
    prune(conn, now)?;
    conn.prepare_cached("SELECT query FROM search_history ORDER BY at DESC, id DESC")?
        .query_map([], |r| r.get(0))?
        .collect()
}

pub fn add(conn: &Connection, query: &str, now: i64) -> rusqlite::Result<()> {
    let text = trim(query);
    if text.is_empty() {
        return Ok(());
    }
    conn.execute_batch("SAVEPOINT search_history")?;
    let result = (|| {
        conn.prepare_cached("DELETE FROM search_history WHERE query = ?")?
            .execute([text])?;
        conn.prepare_cached("INSERT INTO search_history (at, query) VALUES (?, ?)")?
            .execute(params![now, text])?;
        prune(conn, now)
    })();
    match result {
        Ok(()) => conn.execute_batch("RELEASE search_history"),
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO search_history; RELEASE search_history");
            Err(err)
        }
    }
}

pub fn clear(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("DELETE FROM search_history")
}
