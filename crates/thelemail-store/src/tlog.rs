use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogState {
    pub origin: String,
    pub tree_size: u64,
    pub root_hash: Vec<u8>,
    pub updated_at: i64,
}

fn out_of_range() -> StoreError {
    StoreError::Sqlite(rusqlite::Error::IntegralValueOutOfRange(1, i64::MAX))
}

pub fn state(conn: &Connection, origin: &str) -> Result<Option<LogState>, StoreError> {
    let row = conn
        .query_row(
            "SELECT origin, tree_size, root_hash, updated_at FROM tlog_state WHERE origin = ?1",
            [origin],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    row.map(|(origin, size, root_hash, updated_at)| {
        Ok(LogState {
            origin,
            tree_size: u64::try_from(size).map_err(|_| out_of_range())?,
            root_hash,
            updated_at,
        })
    })
    .transpose()
}

pub fn put_state(conn: &Connection, state: &LogState) -> Result<(), StoreError> {
    let size = i64::try_from(state.tree_size).map_err(|_| out_of_range())?;
    conn.execute(
        "INSERT INTO tlog_state (origin, tree_size, root_hash, updated_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(origin) DO UPDATE SET tree_size = excluded.tree_size, \
         root_hash = excluded.root_hash, updated_at = excluded.updated_at",
        params![state.origin, size, state.root_hash, state.updated_at],
    )?;
    Ok(())
}
