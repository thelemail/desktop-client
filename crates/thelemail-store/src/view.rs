use std::collections::BTreeMap;

use rusqlite::{Connection, params_from_iter, types::Value};

use crate::db::StoreError;
use crate::list::MirrorRow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewScope {
    State(String),
    Folders(Vec<String>),
    Starred,
    Labels(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorView {
    pub scope: ViewScope,
    pub direction: Option<String>,
    pub starred: bool,
    pub unread: bool,
    pub attach: bool,
    pub labels: Vec<String>,
    pub oldest: bool,
    pub threaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadAgg {
    pub key: String,
    pub message_count: u64,
    pub unread_count: u64,
    pub has_attachments: bool,
    pub starred: bool,
    pub label_counts: BTreeMap<String, u64>,
}

#[derive(Debug)]
pub struct ViewRow {
    pub row: MirrorRow,
    pub snoozed_until: Option<String>,
    pub thread: Option<ThreadAgg>,
}

const LABEL_VIEW_STATES: &str = "('inbox', 'archive', 'folder', 'snoozed')";
const STARRED_STATES: &str = "('inbox', 'archive', 'folder')";

const ROW_COLUMNS: &str = "id, direction, mailbox_state, subject, sender_display, sender_address, \
     recipients_json, snippet, display_date, stored_at, read, starred, attachment_count, \
     thread_root_id, labels_json, folder_id, returns_to_archive, attested_sender_address, \
     bimi_domain, trust_tier, snoozed_until";

fn json_list(ids: &[String]) -> Value {
    Value::Text(serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_owned()))
}

fn predicate(view: &MirrorView, alias: &str, args: &mut Vec<Value>) -> String {
    let mut sql = format!("{alias}.deleted = 0");
    match &view.scope {
        ViewScope::State(state) => {
            args.push(Value::Text(state.clone()));
            sql.push_str(&format!(" AND {alias}.mailbox_state = ?{}", args.len()));
        }
        ViewScope::Folders(ids) => {
            args.push(json_list(ids));
            sql.push_str(&format!(
                " AND {alias}.mailbox_state = 'folder' AND {alias}.folder_id IN \
                 (SELECT value FROM json_each(?{}))",
                args.len()
            ));
        }
        ViewScope::Starred => {
            sql.push_str(&format!(" AND {alias}.mailbox_state IN {STARRED_STATES}"));
        }
        ViewScope::Labels(ids) => {
            sql.push_str(&format!(
                " AND {alias}.mailbox_state IN {LABEL_VIEW_STATES}"
            ));
            args.push(json_list(ids));
            sql.push_str(&labels_clause(alias, args.len()));
        }
    }
    if let Some(direction) = &view.direction {
        args.push(Value::Text(direction.clone()));
        sql.push_str(&format!(" AND {alias}.direction = ?{}", args.len()));
    }
    if view.starred || view.scope == ViewScope::Starred {
        sql.push_str(&format!(" AND {alias}.starred = 1"));
    }
    if view.unread {
        sql.push_str(&format!(" AND {alias}.read = 0"));
    }
    if view.attach {
        sql.push_str(&format!(" AND {alias}.attachment_count > 0"));
    }
    if !view.labels.is_empty() {
        args.push(json_list(&view.labels));
        sql.push_str(&labels_clause(alias, args.len()));
    }
    sql
}

fn labels_clause(alias: &str, param: usize) -> String {
    format!(
        " AND EXISTS (SELECT 1 FROM json_each({alias}.labels_json) j \
         WHERE j.value IN (SELECT value FROM json_each(?{param})))"
    )
}

fn member_scope(view: &MirrorView, alias: &str, args: &mut Vec<Value>) -> String {
    let mut sql = format!(
        "{alias}.deleted = 0 AND COALESCE({alias}.thread_root_id, {alias}.id) = s.tkey \
         AND ({alias}.mailbox_state NOT IN ('trash', 'spam')"
    );
    if let ViewScope::State(state) = &view.scope {
        args.push(Value::Text(state.clone()));
        sql.push_str(&format!(" OR {alias}.mailbox_state = ?{}", args.len()));
    }
    sql.push(')');
    sql
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(MirrorRow, Option<String>)> {
    Ok((
        MirrorRow {
            id: row.get(0)?,
            direction: row.get(1)?,
            mailbox_state: row.get(2)?,
            subject: row.get(3)?,
            sender_display: row.get(4)?,
            sender_address: row.get(5)?,
            recipients_json: row.get(6)?,
            snippet: row.get(7)?,
            display_date: row.get(8)?,
            stored_at: row.get(9)?,
            read: row.get::<_, i64>(10)? != 0,
            starred: row.get::<_, i64>(11)? != 0,
            attachment_count: row.get(12)?,
            thread_root_id: row.get(13)?,
            labels_json: row.get(14)?,
            folder_id: row.get(15)?,
            returns_to_archive: row.get::<_, i64>(16)? != 0,
            attested_sender_address: row.get(17)?,
            bimi_domain: row.get(18)?,
            trust_tier: row.get(19)?,
        },
        row.get(20)?,
    ))
}

pub fn list_view(
    conn: &Connection,
    view: &MirrorView,
    limit: usize,
) -> Result<Vec<ViewRow>, StoreError> {
    let order = if view.oldest { "ASC" } else { "DESC" };
    let mut args: Vec<Value> = Vec::new();
    let pred = predicate(view, "m", &mut args);
    if !view.threaded {
        args.push(Value::Integer(limit as i64));
        let sql = format!(
            "SELECT {ROW_COLUMNS} FROM messages m WHERE {pred} \
             ORDER BY m.stored_at {order}, m.id {order} LIMIT ?{}",
            args.len()
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(args.iter()), read_row)?;
        let mut out = Vec::new();
        for row in rows {
            let (row, snoozed_until) = row?;
            out.push(ViewRow {
                row,
                snoozed_until,
                thread: None,
            });
        }
        return Ok(out);
    }

    args.push(Value::Integer(limit as i64));
    let limit_param = args.len();
    let counted = member_scope(view, "m2", &mut args);
    let labelled = member_scope(view, "m3", &mut args);
    let sql = format!(
        "WITH scoped AS ( \
           SELECT m.*, COALESCE(m.thread_root_id, m.id) AS tkey, \
                  ROW_NUMBER() OVER (PARTITION BY COALESCE(m.thread_root_id, m.id) \
                                     ORDER BY m.stored_at DESC, m.id DESC) AS rn \
           FROM messages m WHERE {pred} \
         ), s AS ( \
           SELECT * FROM scoped WHERE rn = 1 \
           ORDER BY stored_at {order}, id {order} LIMIT ?{limit_param} \
         ) \
         SELECT {ROW_COLUMNS}, tkey, \
           (SELECT COUNT(DISTINCT COALESCE(m2.external_message_id, m2.id)) FROM messages m2 WHERE {counted}), \
           (SELECT COUNT(*) FROM messages m2 WHERE {counted} AND m2.direction = 'received' AND m2.read = 0), \
           (SELECT COALESCE(MAX(m2.attachment_count > 0), 0) FROM messages m2 WHERE {counted}), \
           (SELECT COALESCE(MAX(m2.starred), 0) FROM messages m2 WHERE {counted}), \
           (SELECT json_group_object(label, n) FROM ( \
              SELECT j.value AS label, COUNT(DISTINCT COALESCE(m3.external_message_id, m3.id)) AS n \
              FROM messages m3, json_each(m3.labels_json) j WHERE {labelled} GROUP BY j.value)) \
         FROM s ORDER BY stored_at {order}, id {order}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args.iter()), |row| {
        let (base, snoozed_until) = read_row(row)?;
        let labels: Option<String> = row.get(26)?;
        Ok(ViewRow {
            row: base,
            snoozed_until,
            thread: Some(ThreadAgg {
                key: row.get(21)?,
                message_count: row.get::<_, i64>(22)?.max(0) as u64,
                unread_count: row.get::<_, i64>(23)?.max(0) as u64,
                has_attachments: row.get::<_, i64>(24)? != 0,
                starred: row.get::<_, i64>(25)? != 0,
                label_counts: labels
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or_default(),
            }),
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn rows_by_ids(conn: &Connection, ids: &[String]) -> Result<Vec<ViewRow>, StoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let counted = "m2.deleted = 0 AND COALESCE(m2.thread_root_id, m2.id) = s.tkey \
                   AND (m2.mailbox_state NOT IN ('trash', 'spam') OR m2.mailbox_state = s.mailbox_state)";
    let labelled = counted.replace("m2.", "m3.");
    let sql = format!(
        "WITH s AS ( \
           SELECT m.*, COALESCE(m.thread_root_id, m.id) AS tkey FROM messages m \
           WHERE m.id IN (SELECT value FROM json_each(?1)) AND m.deleted = 0 \
         ) \
         SELECT {ROW_COLUMNS}, tkey, \
           (SELECT COUNT(DISTINCT COALESCE(m2.external_message_id, m2.id)) FROM messages m2 WHERE {counted}), \
           (SELECT COUNT(*) FROM messages m2 WHERE {counted} AND m2.direction = 'received' AND m2.read = 0), \
           (SELECT COALESCE(MAX(m2.attachment_count > 0), 0) FROM messages m2 WHERE {counted}), \
           (SELECT COALESCE(MAX(m2.starred), 0) FROM messages m2 WHERE {counted}), \
           (SELECT json_group_object(label, n) FROM ( \
              SELECT j.value AS label, COUNT(DISTINCT COALESCE(m3.external_message_id, m3.id)) AS n \
              FROM messages m3, json_each(m3.labels_json) j WHERE {labelled} GROUP BY j.value)) \
         FROM s"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([json_list(ids)], |row| {
        let (base, snoozed_until) = read_row(row)?;
        let labels: Option<String> = row.get(26)?;
        Ok(ViewRow {
            row: base,
            snoozed_until,
            thread: Some(ThreadAgg {
                key: row.get(21)?,
                message_count: row.get::<_, i64>(22)?.max(0) as u64,
                unread_count: row.get::<_, i64>(23)?.max(0) as u64,
                has_attachments: row.get::<_, i64>(24)? != 0,
                starred: row.get::<_, i64>(25)? != 0,
                label_counts: labels
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or_default(),
            }),
        })
    })?;
    let mut found: Vec<ViewRow> = rows.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(found.len());
    for id in ids {
        if let Some(i) = found.iter().position(|r| &r.row.id == id) {
            out.push(found.swap_remove(i));
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateUpdate {
    pub id: String,
    pub mailbox_state: String,
    pub folder_id: Option<String>,
    pub returns_to_archive: bool,
    pub starred: bool,
    pub read: bool,
    pub snoozed_until: Option<String>,
}

pub fn apply_state(conn: &Connection, state: &StateUpdate) -> Result<bool, StoreError> {
    let updated = conn.execute(
        "UPDATE messages SET mailbox_state = ?2, folder_id = ?3, returns_to_archive = ?4, \
           starred = ?5, read = ?6, snoozed_until = ?7 \
         WHERE id = ?1 AND dirty = 0 AND deleted = 0",
        rusqlite::params![
            state.id,
            state.mailbox_state,
            state.folder_id,
            state.returns_to_archive as i64,
            state.starred as i64,
            state.read as i64,
            state.snoozed_until,
        ],
    )?;
    if updated > 0 {
        crate::index::refresh(conn, &state.id)?;
    }
    Ok(updated > 0)
}

pub fn apply_labels(conn: &Connection, id: &str, labels: &[String]) -> Result<bool, StoreError> {
    let json = serde_json::to_string(labels).unwrap_or_else(|_| "[]".to_owned());
    let updated = conn.execute(
        "UPDATE messages SET labels_json = ?2 WHERE id = ?1 AND dirty = 0 AND deleted = 0",
        rusqlite::params![id, json],
    )?;
    if updated > 0 {
        crate::index::refresh(conn, id)?;
    }
    Ok(updated > 0)
}

pub fn forget(conn: &Connection, id: &str) -> Result<(), StoreError> {
    conn.execute("UPDATE messages SET deleted = 1 WHERE id = ?1", [id])?;
    conn.execute(
        "DELETE FROM bodies WHERE rowid = (SELECT rowid FROM messages WHERE id = ?1)",
        [id],
    )?;
    Ok(())
}
