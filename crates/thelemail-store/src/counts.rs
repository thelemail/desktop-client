use rusqlite::{Connection, params};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountRow {
    pub scope: String,
    pub total: u64,
    pub unread: u64,
}

impl CountRow {
    pub fn new(scope: impl Into<String>, total: u64, unread: u64) -> Self {
        Self {
            scope: scope.into(),
            total,
            unread,
        }
    }
}

fn out_of_range() -> StoreError {
    StoreError::Sqlite(rusqlite::Error::IntegralValueOutOfRange(1, i64::MAX))
}

fn stored(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| out_of_range())
}

fn loaded(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| out_of_range())
}

pub fn all(conn: &Connection) -> Result<Vec<CountRow>, StoreError> {
    let mut stmt =
        conn.prepare("SELECT scope, total, unread FROM mailbox_counts ORDER BY scope")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (scope, total, unread) = row?;
        Ok(CountRow {
            scope,
            total: loaded(total)?,
            unread: loaded(unread)?,
        })
    })
    .collect()
}

pub fn replace(
    conn: &Connection,
    owned: &[&str],
    rows: &[CountRow],
    updated_at: &str,
) -> Result<(), StoreError> {
    let tx = conn.unchecked_transaction()?;
    for scope in owned {
        if let Some(prefix) = scope.strip_suffix('*') {
            tx.execute(
                "DELETE FROM mailbox_counts WHERE substr(scope, 1, length(?1)) = ?1",
                [prefix],
            )?;
        } else {
            tx.execute("DELETE FROM mailbox_counts WHERE scope = ?1", [scope])?;
        }
    }
    for row in rows {
        tx.execute(
            "INSERT INTO mailbox_counts (scope, total, unread, updated_at) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(scope) DO UPDATE SET total = excluded.total, unread = excluded.unread, \
             updated_at = excluded.updated_at",
            params![
                row.scope,
                stored(row.total)?,
                stored(row.unread)?,
                updated_at
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}
