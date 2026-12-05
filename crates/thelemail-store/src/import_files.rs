use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFile {
    pub id: String,
    pub name: String,
    pub size: i64,
    pub content_hash: String,
    pub has_bytes: bool,
    pub status: String,
    pub error: Option<String>,
    pub message_id: Option<String>,
    pub added_at: i64,
}

const COLUMNS: &str =
    "id, name, size, content_hash, bytes IS NOT NULL, status, error, message_id, added_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ImportFile> {
    Ok(ImportFile {
        id: r.get(0)?,
        name: r.get(1)?,
        size: r.get(2)?,
        content_hash: r.get(3)?,
        has_bytes: r.get(4)?,
        status: r.get(5)?,
        error: r.get(6)?,
        message_id: r.get(7)?,
        added_at: r.get(8)?,
    })
}

pub fn queue(
    conn: &Connection,
    file: &ImportFile,
    bytes: &[u8],
    pending: &str,
    now: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO import_files
           (id, name, size, content_hash, bytes, status, error, message_id, added_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7, ?7)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           bytes = excluded.bytes,
           status = excluded.status,
           error = NULL,
           message_id = NULL,
           updated_at = excluded.updated_at",
        params![
            file.id,
            file.name,
            file.size,
            file.content_hash,
            bytes,
            pending,
            now
        ],
    )?;
    Ok(())
}

pub fn all(conn: &Connection) -> Result<Vec<ImportFile>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM import_files ORDER BY added_at, id"
    ))?;
    let rows = stmt.query_map([], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn bytes(conn: &Connection, id: &str) -> Result<Option<Vec<u8>>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT bytes FROM import_files WHERE id = ?1",
            params![id],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()?
        .flatten())
}

pub fn finish(
    conn: &Connection,
    id: &str,
    status: &str,
    error: Option<&str>,
    message_id: Option<&str>,
    now: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE import_files
         SET status = ?2, error = ?3, message_id = ?4, bytes = NULL, updated_at = ?5
         WHERE id = ?1",
        params![id, status, error, message_id, now],
    )?;
    Ok(())
}

pub fn clear(conn: &Connection, statuses: &[&str]) -> Result<(), StoreError> {
    for status in statuses {
        conn.execute(
            "DELETE FROM import_files WHERE status = ?1",
            params![status],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::migrate;

    fn open() -> Connection {
        let conn = Connection::open_in_memory().expect("open");
        migrate(&conn).expect("migrate");
        conn
    }

    fn file(id: &str, at: i64) -> ImportFile {
        ImportFile {
            id: id.into(),
            name: format!("{id}.eml"),
            size: 3,
            content_hash: format!("h-{id}"),
            has_bytes: true,
            status: "pending".into(),
            error: None,
            message_id: None,
            added_at: at,
        }
    }

    #[test]
    fn a_finished_file_drops_its_bytes_and_keeps_its_outcome() {
        let conn = open();
        queue(&conn, &file("a", 1), b"abc", "pending", 1).unwrap();
        queue(&conn, &file("b", 2), b"def", "pending", 2).unwrap();
        assert_eq!(bytes(&conn, "a").unwrap().as_deref(), Some(&b"abc"[..]));
        finish(&conn, "a", "done", None, Some("m1"), 5).unwrap();
        assert_eq!(bytes(&conn, "a").unwrap(), None);
        let rows = all(&conn).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].status, "done");
        assert!(!rows[0].has_bytes);
        assert_eq!(rows[0].message_id.as_deref(), Some("m1"));
        assert!(rows[1].has_bytes);
    }

    #[test]
    fn requeueing_a_failed_file_restores_its_bytes_and_keeps_its_place() {
        let conn = open();
        queue(&conn, &file("a", 1), b"abc", "pending", 1).unwrap();
        finish(&conn, "a", "failed", Some("boom"), None, 2).unwrap();
        queue(&conn, &file("a", 9), b"abc", "pending", 9).unwrap();
        let rows = all(&conn).unwrap();
        assert_eq!(rows[0].status, "pending");
        assert_eq!(rows[0].error, None);
        assert_eq!(rows[0].added_at, 1);
        assert!(rows[0].has_bytes);
    }

    #[test]
    fn clearing_removes_only_the_given_states() {
        let conn = open();
        queue(&conn, &file("a", 1), b"a", "pending", 1).unwrap();
        queue(&conn, &file("b", 2), b"b", "pending", 2).unwrap();
        finish(&conn, "b", "duplicate", None, Some("m"), 3).unwrap();
        clear(&conn, &["done", "duplicate", "failed"]).unwrap();
        let rows = all(&conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "a");
    }
}
