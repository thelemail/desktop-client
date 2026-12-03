use rusqlite::{Connection, OptionalExtension, params};

use crate::db::StoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pins {
    Contacts,
    Own,
}

impl Pins {
    fn table(self) -> &'static str {
        match self {
            Self::Contacts => "directory_seen",
            Self::Own => "directory_own_seen",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenRecord {
    pub address: String,
    pub version: u64,
    pub key_fingerprint: String,
    pub account_id: Option<String>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub pq_key_fingerprint: Option<String>,
    pub identity: Option<IdentityMark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct IdentityMark {
    pub epoch: i64,
    pub revision: i64,
}

pub fn seen(
    conn: &Connection,
    pins: Pins,
    address: &str,
) -> Result<Option<SeenRecord>, StoreError> {
    let sql = format!(
        "SELECT address, version, key_fingerprint, account_id, first_seen_at, last_seen_at, \
         pq_key_fingerprint, identity_epoch, identity_revision \
         FROM {} WHERE address = ?1",
        pins.table()
    );
    Ok(conn
        .query_row(&sql, [address], |row| {
            Ok(SeenRecord {
                address: row.get(0)?,
                version: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                key_fingerprint: row.get(2)?,
                account_id: row.get(3)?,
                first_seen_at: row.get(4)?,
                last_seen_at: row.get(5)?,
                pq_key_fingerprint: row.get(6)?,
                identity: match (row.get(7)?, row.get(8)?) {
                    (Some(epoch), Some(revision)) => Some(IdentityMark { epoch, revision }),
                    _ => None,
                },
            })
        })
        .optional()?)
}

pub fn own_post_quantum(conn: &Connection) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM directory_own_seen \
         WHERE pq_key_fingerprint IS NOT NULL AND pq_key_fingerprint != '')",
        [],
        |row| row.get(0),
    )?)
}

pub fn upsert_seen(conn: &Connection, pins: Pins, record: &SeenRecord) -> Result<(), StoreError> {
    let sql = format!(
        "INSERT INTO {} (address, version, key_fingerprint, account_id, first_seen_at, last_seen_at, \
         pq_key_fingerprint, identity_epoch, identity_revision) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
         ON CONFLICT(address) DO UPDATE SET version = excluded.version, \
         key_fingerprint = excluded.key_fingerprint, account_id = excluded.account_id, \
         first_seen_at = excluded.first_seen_at, last_seen_at = excluded.last_seen_at, \
         pq_key_fingerprint = excluded.pq_key_fingerprint, \
         identity_epoch = excluded.identity_epoch, identity_revision = excluded.identity_revision",
        pins.table()
    );
    let version = i64::try_from(record.version)
        .map_err(|_| StoreError::Sqlite(rusqlite::Error::IntegralValueOutOfRange(1, i64::MAX)))?;
    conn.execute(
        &sql,
        params![
            record.address,
            version,
            record.key_fingerprint,
            record.account_id,
            record.first_seen_at,
            record.last_seen_at,
            record.pq_key_fingerprint,
            record.identity.map(|i| i.epoch),
            record.identity.map(|i| i.revision)
        ],
    )?;
    Ok(())
}
