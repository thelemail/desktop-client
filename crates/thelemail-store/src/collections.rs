use rusqlite::{Connection, params};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionRow {
    pub id: String,
    pub kind: String,
    pub parent_id: Option<String>,
    pub position: f64,
    pub rev: i64,
    pub sealed_meta: String,
}

pub fn all(conn: &Connection) -> Result<Vec<CollectionRow>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, kind, parent_id, position, rev, sealed_meta FROM mail_collections ORDER BY id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(CollectionRow {
            id: row.get(0)?,
            kind: row.get(1)?,
            parent_id: row.get(2)?,
            position: row.get(3)?,
            rev: row.get(4)?,
            sealed_meta: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn replace(
    conn: &Connection,
    rows: &[CollectionRow],
    updated_at: &str,
) -> Result<(), StoreError> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM mail_collections", [])?;
    for row in rows {
        tx.execute(
            "INSERT INTO mail_collections (id, kind, parent_id, position, rev, sealed_meta, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.id,
                row.kind,
                row.parent_id,
                row.position,
                row.rev,
                row.sealed_meta,
                updated_at
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}
