use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

pub fn mark(conn: &Connection, account_id: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT mark FROM account_head_mark WHERE account_id = ?1",
            [account_id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn advance(
    conn: &Connection,
    account_id: &str,
    state_revision: i64,
    mark: &str,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO account_head_mark (account_id, state_revision, mark) VALUES (?1, ?2, ?3) \
         ON CONFLICT(account_id) DO UPDATE SET state_revision = excluded.state_revision, \
         mark = excluded.mark WHERE excluded.state_revision > account_head_mark.state_revision",
        params![account_id, state_revision, mark],
    )?;
    Ok(())
}
