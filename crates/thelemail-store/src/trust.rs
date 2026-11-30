use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::db::StoreError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredVerdict {
    pub state: String,
    pub key_fingerprint_hex: Option<String>,
    pub signed_at_millis: Option<i64>,
    pub previous_key_retired_at_millis: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DomainAuth {
    pub spf: Option<String>,
    pub dkim: Option<String>,
    pub dmarc: Option<String>,
}

pub fn put_verdict(
    conn: &Connection,
    message_id: &str,
    verdict: Option<&StoredVerdict>,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE messages SET signature_verdict = ?2, signature_key_fp = ?3, \
         signature_signed_at = ?4, signature_retired_at = ?5, trust_tier = NULL, trust_at = NULL \
         WHERE id = ?1",
        params![
            message_id,
            verdict.map(|v| v.state.as_str()),
            verdict.and_then(|v| v.key_fingerprint_hex.as_deref()),
            verdict.and_then(|v| v.signed_at_millis),
            verdict.and_then(|v| v.previous_key_retired_at_millis),
        ],
    )?;
    Ok(())
}

pub fn put_tier(
    conn: &Connection,
    message_id: &str,
    tier: Option<&str>,
    at_millis: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE messages SET trust_tier = ?2, trust_at = ?3 WHERE id = ?1",
        params![message_id, tier, tier.map(|_| at_millis)],
    )?;
    Ok(())
}

pub fn sender_messages(conn: &Connection, address: &str) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id FROM messages \
         WHERE deleted = 0 AND direction <> 'sent' AND lower(trim(sender_address)) = ?1 \
         ORDER BY stored_at DESC",
    )?;
    let rows = stmt.query_map([address.trim().to_lowercase()], |row| row.get(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn untiered(conn: &Connection, limit: usize) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT m.id FROM messages m JOIN bodies b ON b.rowid = m.rowid \
         WHERE m.deleted = 0 AND m.direction <> 'sent' AND m.trust_tier IS NULL \
         ORDER BY m.stored_at DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit as i64], |row| row.get(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
