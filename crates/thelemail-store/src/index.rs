use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thelemail_search::artifact::{DocumentPayload, SETTLED_ATTACHMENT};
use thelemail_search::attachments::{Queued, rollup};
use thelemail_search::extract::{LIMITS, Outcome, extract_mime};
use thelemail_search::regions::regions;
use thelemail_search::types::{
    Attachment, Collection, CollectionType, Part, Participant, PutResult, SearchDocument,
    SourceKey, SourceMetadata, coverage, dimension, field, flag, kind, role,
};
use thelemail_search::writer;

use crate::db::StoreError;

pub const MESSAGE_FLAGS: i64 = flag::READ
    | flag::STARRED
    | flag::INBOX
    | flag::ARCHIVE
    | flag::SENT
    | flag::SPAM
    | flag::TRASH
    | flag::SNOOZED;

const SIZE_VERSION: i64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedParty {
    pub role: i64,
    #[serde(default)]
    pub name: String,
    pub address: String,
}

pub fn recipient_role(kind: &str) -> i64 {
    match kind {
        "cc" => role::CC,
        "bcc" => role::BCC,
        _ => role::TO,
    }
}

#[derive(Deserialize)]
struct ReplyTo {
    #[serde(default)]
    display: String,
    #[serde(default)]
    address: String,
}

struct Row {
    rowid: i64,
    id: String,
    direction: String,
    mailbox_state: String,
    starred: bool,
    read: bool,
    stored_at: String,
    thread_root_id: Option<String>,
    external_message_id: Option<String>,
    labels_json: String,
    folder_id: Option<String>,
    subject: String,
    sender_display: String,
    sender_address: String,
    participants_json: String,
    reply_to_json: String,
    delivered_to: String,
    snippet: String,
    decrypted: bool,
    deleted: bool,
    attachment_count: i64,
}

fn load(conn: &Connection, id: &str) -> rusqlite::Result<Option<Row>> {
    conn.prepare_cached(
        "SELECT rowid, id, direction, mailbox_state, starred, read, stored_at, thread_root_id, \
                external_message_id, labels_json, folder_id, subject, sender_display, sender_address, \
                participants_json, reply_to_json, delivered_to, snippet, preview_state, deleted, attachment_count \
         FROM messages WHERE id = ?1",
    )?
    .query_row([id], |r| {
        Ok(Row {
            rowid: r.get(0)?,
            id: r.get(1)?,
            direction: r.get(2)?,
            mailbox_state: r.get(3)?,
            starred: r.get::<_, i64>(4)? != 0,
            read: r.get::<_, i64>(5)? != 0,
            stored_at: r.get(6)?,
            thread_root_id: r.get(7)?,
            external_message_id: r.get(8)?,
            labels_json: r.get(9)?,
            folder_id: r.get(10)?,
            subject: r.get(11)?,
            sender_display: r.get(12)?,
            sender_address: r.get(13)?,
            participants_json: r.get(14)?,
            reply_to_json: r.get(15)?,
            delivered_to: r.get(16)?,
            snippet: r.get(17)?,
            decrypted: r.get::<_, String>(18)? == "ok",
            deleted: r.get::<_, i64>(19)? != 0,
            attachment_count: r.get(20)?,
        })
    })
    .optional()
}

fn millis(iso: &str) -> i64 {
    iso.parse::<jiff::Timestamp>()
        .map(|t| t.as_millisecond())
        .unwrap_or(0)
}

fn flags(row: &Row, attachments: bool) -> i64 {
    let mut flags = 0;
    if row.read {
        flags |= flag::READ;
    }
    if row.starred {
        flags |= flag::STARRED;
    }
    if row.direction == "sent" {
        flags |= flag::SENT;
    }
    flags |= match row.mailbox_state.as_str() {
        "inbox" => flag::INBOX,
        "archive" => flag::ARCHIVE,
        "spam" => flag::SPAM,
        "trash" => flag::TRASH,
        "snoozed" => flag::SNOOZED,
        _ => 0,
    };
    if attachments {
        flags |= flag::ATTACHMENTS;
    }
    flags
}

fn collections(row: &Row) -> Vec<Collection> {
    let mut out = Vec::new();
    if let Some(folder) = row.folder_id.as_ref().filter(|f| !f.is_empty()) {
        out.push(Collection {
            id: folder.clone(),
            kind: CollectionType::Folder,
        });
    }
    let labels: Vec<String> = serde_json::from_str(&row.labels_json).unwrap_or_default();
    out.extend(labels.into_iter().map(|id| Collection {
        id,
        kind: CollectionType::Label,
    }));
    out
}

struct Separate {
    id: String,
    filename: String,
    mime: String,
    size: i64,
    inline: bool,
    loaded: bool,
}

fn separate(conn: &Connection, rowid: i64) -> rusqlite::Result<Vec<Separate>> {
    conn.prepare_cached(
        "SELECT id, filename, content_type, plaintext_size, is_inline, header_loaded \
         FROM attachments WHERE message_rowid = ?1 ORDER BY ordinal, id",
    )?
    .query_map([rowid], |r| {
        Ok(Separate {
            id: r.get(0)?,
            filename: r.get(1)?,
            mime: r.get(2)?,
            size: r.get(3)?,
            inline: r.get::<_, i64>(4)? != 0,
            loaded: r.get::<_, i64>(5)? != 0,
        })
    })?
    .collect()
}

fn content_revision(decrypted: bool, body: bool, known: usize, loaded: usize, failed: bool) -> i64 {
    let body = match (body, failed) {
        (true, _) => 4,
        (false, true) => 2,
        (false, false) => 0,
    };
    i64::from(decrypted) + body + 8 * (known + loaded) as i64
}

fn participants(row: &Row) -> Vec<Participant> {
    let mut out = Vec::new();
    let sender = row.sender_address.trim();
    if !sender.is_empty() {
        out.push(Participant {
            role: role::FROM,
            name: row.sender_display.clone(),
            address: sender.to_owned(),
        });
    }
    let recipients: Vec<IndexedParty> =
        serde_json::from_str(&row.participants_json).unwrap_or_default();
    out.extend(
        recipients
            .into_iter()
            .filter(|p| !p.address.trim().is_empty())
            .map(|p| Participant {
                role: p.role,
                name: p.name,
                address: p.address.trim().to_owned(),
            }),
    );
    let reply_to: Vec<ReplyTo> = serde_json::from_str(&row.reply_to_json).unwrap_or_default();
    out.extend(
        reply_to
            .into_iter()
            .filter(|p| !p.address.trim().is_empty())
            .map(|p| Participant {
                role: role::REPLY_TO,
                name: p.display,
                address: p.address.trim().to_owned(),
            }),
    );
    let delivered = row.delivered_to.trim();
    if !delivered.is_empty() {
        out.push(Participant {
            role: role::DELIVERED_TO,
            name: String::new(),
            address: delivered.to_owned(),
        });
    }
    out
}

pub fn rebuild(conn: &Connection, id: &str) -> Result<Option<i64>, StoreError> {
    if crate::search_db::is_attached(conn) {
        conn.prepare_cached(
            "UPDATE search_sources SET content_rev = 0 WHERE kind = ?1 AND source_id = ?2",
        )?
        .execute(rusqlite::params![kind::MESSAGE, id])?;
    }
    refresh(conn, id)
}

pub fn refresh(conn: &Connection, id: &str) -> Result<Option<i64>, StoreError> {
    if !crate::search_db::is_attached(conn) {
        crate::search_db::mark_dirty(conn, id)?;
        return Ok(None);
    }
    let key = SourceKey::message(id);
    let Some(row) = load(conn, id)? else {
        return Ok(writer::delete(conn, &key)?);
    };
    if row.deleted {
        return Ok(writer::delete(conn, &key)?);
    }
    let body: Option<(Option<String>, Option<Vec<u8>>, i64)> = conn
        .prepare_cached("SELECT plain_text, mime, size_bytes FROM bodies WHERE rowid = ?1")?
        .query_row([row.rowid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let attachments = separate(conn, row.rowid)?;
    let loaded = attachments.iter().filter(|a| a.loaded).count();
    let failed = crate::body_failures::failed(conn, row.rowid)?.is_some();
    let revision = content_revision(
        row.decrypted,
        body.is_some(),
        attachments.len(),
        loaded,
        failed,
    );
    let existing = writer::find(conn, &key)?;
    let metadata_revision = existing.map_or(1, |e| e.metadata_rev + 1);
    let thread_id = Some(row.thread_root_id.clone().unwrap_or_else(|| row.id.clone()));
    let date = millis(&row.stored_at);

    let hydrated = thelemail_search::share::is_hydrated(conn, id)?;
    if let Some(existing) = existing
        && (existing.content_rev >= revision || hydrated)
    {
        let has_attachments: bool = conn
            .prepare_cached("SELECT flags FROM search_sources WHERE id = ?1")?
            .query_row([existing.id], |r| r.get::<_, i64>(0))?
            & flag::ATTACHMENTS
            != 0;
        let meta = SourceMetadata {
            metadata_revision,
            thread_id,
            date,
            flags: flags(&row, has_attachments),
            known_flags: MESSAGE_FLAGS,
            collections: collections(&row),
        };
        writer::update_metadata(conn, &key, &meta)?;
        return Ok(Some(existing.id));
    }

    let mut doc_attachments: Vec<Attachment> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    let mut message_id = row.external_message_id.clone().filter(|m| !m.is_empty());
    let mut list_id = None;
    let mut size = 0;
    let mut size_version = 0;
    let mut cov = BTreeMap::new();
    cov.insert(
        dimension::METADATA,
        if row.decrypted {
            coverage::COMPLETE
        } else {
            coverage::LOCKED
        },
    );
    let pending_headers = attachments.iter().any(|a| !a.loaded);

    let mut warnings = 0;
    let mut subject = Some(row.subject.clone()).filter(|s| !s.is_empty());
    let mut doc_participants = participants(&row);
    match &body {
        Some((text, mime, stored)) => {
            match mime.as_deref().map(|m| extract_mime(m, LIMITS)) {
                Some(ex) if ex.outcome == Outcome::Malformed => {
                    cov.insert(dimension::BODY, coverage::FAILED);
                }
                Some(ex) => {
                    doc_attachments.extend(ex.attachments.iter().map(|a| Attachment {
                        attachment_id: a.attachment_id.clone(),
                        filename: a.filename.clone(),
                        mime: a.mime.clone(),
                        size: a.size,
                        inline: a.inline,
                    }));
                    if message_id.is_none() {
                        message_id = ex.message_id.clone();
                    }
                    list_id = ex.list_id.clone();
                    if ex.subject.is_some() {
                        subject = ex.subject.clone();
                    }
                    if !ex.participants.is_empty() {
                        let delivered: Vec<Participant> = doc_participants
                            .into_iter()
                            .filter(|p| p.role == role::DELIVERED_TO)
                            .collect();
                        doc_participants = ex
                            .participants
                            .iter()
                            .map(|p| Participant {
                                role: p.role,
                                name: p.name.clone(),
                                address: p.address.clone(),
                            })
                            .chain(delivered)
                            .collect();
                    }
                    warnings = ex.warnings;
                    parts.extend(ex.parts.into_iter().map(|p| Part {
                        field: p.field,
                        text: p.text,
                        attachment_id: None,
                        locator: Some(p.locator),
                        place: None,
                    }));
                    cov.insert(
                        dimension::BODY,
                        match ex.outcome {
                            Outcome::ResourceLimited => coverage::RESOURCE_LIMITED,
                            _ => coverage::COMPLETE,
                        },
                    );
                }
                None => {
                    parts.extend(regions(text.as_deref().unwrap_or("")).into_iter().map(|r| {
                        Part {
                            field: r.field,
                            text: r.text,
                            attachment_id: None,
                            locator: Some(0),
                            place: None,
                        }
                    }));
                    cov.insert(dimension::BODY, coverage::COMPLETE);
                }
            }
            size = stored
                + attachments
                    .iter()
                    .filter(|a| a.loaded)
                    .map(|a| a.size)
                    .sum::<i64>();
            if !pending_headers {
                size_version = SIZE_VERSION;
            }
        }
        None => {
            if !row.snippet.is_empty() {
                parts.push(Part {
                    field: field::BODY,
                    text: row.snippet.clone(),
                    attachment_id: None,
                    locator: None,
                    place: None,
                });
            }
            let state = if crate::body_failures::failed(conn, row.rowid)?.is_some() {
                coverage::FAILED
            } else {
                coverage::PENDING
            };
            cov.insert(dimension::BODY, state);
        }
    }
    for a in attachments.iter().filter(|a| a.loaded) {
        doc_attachments.push(Attachment {
            attachment_id: a.id.clone(),
            filename: a.filename.clone(),
            mime: a.mime.to_lowercase(),
            size: a.size,
            inline: a.inline,
        });
    }
    if !doc_attachments.is_empty() || !attachments.is_empty() || row.attachment_count > 0 {
        let state = if body.is_some() && !pending_headers {
            coverage::COMPLETE
        } else {
            coverage::PENDING
        };
        cov.insert(dimension::ATTACHMENT_METADATA, state);
    }
    let queued: Vec<Queued> = doc_attachments
        .iter()
        .filter(|a| !a.inline && a.attachment_id.starts_with("mime:"))
        .map(|a| Queued {
            attachment_id: a.attachment_id.clone(),
            filename: a.filename.clone(),
            mime: a.mime.clone(),
        })
        .chain(attachments.iter().filter(|a| !a.inline).map(|a| Queued {
            attachment_id: a.id.clone(),
            filename: a.filename.clone(),
            mime: a.mime.to_lowercase(),
        }))
        .collect();
    thelemail_search::attachments::queue(conn, &row.id, revision, &queued)?;
    if let Some(state) = rollup(&thelemail_search::attachments::states(
        conn, &row.id, revision,
    )?) {
        cov.insert(dimension::ATTACHMENT_TEXT, state);
    }
    let has_attachments = if body.is_some() {
        doc_attachments.iter().any(|a| !a.inline) || attachments.iter().any(|a| !a.inline)
    } else {
        row.attachment_count > 0
    };
    let doc = SearchDocument {
        kind: kind::MESSAGE,
        source_id: row.id.clone(),
        content_revision: revision,
        metadata_revision,
        thread_id,
        message_id,
        list_id,
        date,
        size,
        flags: flags(&row, has_attachments),
        known_flags: MESSAGE_FLAGS,
        collections: collections(&row),
        subject,
        participants: doc_participants,
        attachments: doc_attachments,
        parts,
        coverage: cov,
        size_version: Some(size_version),
        warnings,
    };
    match writer::put(conn, &doc)? {
        PutResult::Stale => Ok(existing.map(|e| e.id)),
        _ => Ok(writer::find(conn, &key)?.map(|e| e.id)),
    }
}

pub fn hydrate(conn: &Connection, id: &str, doc: &DocumentPayload) -> Result<bool, StoreError> {
    if !crate::search_db::is_attached(conn) {
        return Ok(false);
    }
    let Some(row) = load(conn, id)? else {
        return Ok(false);
    };
    if row.deleted {
        return Ok(false);
    }
    let key = SourceKey::message(id);
    conn.execute_batch("SAVEPOINT search_hydrate")?;
    let result = (|| {
        let existing = writer::find(conn, &key)?;
        let revision = existing.map_or(1, |e| e.content_rev + 1);
        let metadata_revision = existing.map_or(1, |e| e.metadata_rev + 1);
        writer::delete(conn, &key)?;
        let queued: Vec<Queued> = doc
            .attachments
            .iter()
            .filter(|a| !a.inline)
            .map(|a| Queued {
                attachment_id: a.attachment_id.clone(),
                filename: a.filename.clone(),
                mime: a.mime.clone(),
            })
            .collect();
        thelemail_search::attachments::queue(conn, id, revision, &queued)?;
        for st in &doc.attachment_states {
            if SETTLED_ATTACHMENT.contains(&st.state)
                && queued.iter().any(|q| q.attachment_id == st.attachment_id)
            {
                thelemail_search::attachments::adopt(
                    conn,
                    id,
                    &st.attachment_id,
                    st.state,
                    st.epoch,
                )?;
            }
        }
        for ocr in &doc.ocr_states {
            if queued.iter().any(|q| q.attachment_id == ocr.attachment_id) {
                thelemail_search::attachments::adopt_ocr(conn, id, ocr)?;
            }
        }
        let mut cov = BTreeMap::new();
        cov.insert(dimension::METADATA, coverage::COMPLETE);
        cov.insert(dimension::BODY, doc.body);
        if let Some(state) = doc.attachment_metadata {
            cov.insert(dimension::ATTACHMENT_METADATA, state);
        }
        if let Some(state) = rollup(&thelemail_search::attachments::states(conn, id, revision)?) {
            cov.insert(dimension::ATTACHMENT_TEXT, state);
        }
        if let Some(state) = rollup(&thelemail_search::attachments::ocr_states(
            conn, id, revision,
        )?) {
            cov.insert(dimension::OCR, state);
        }
        let has_attachments = !queued.is_empty() || row.attachment_count > 0;
        let search = SearchDocument {
            kind: kind::MESSAGE,
            source_id: row.id.clone(),
            content_revision: revision,
            metadata_revision,
            thread_id: Some(row.thread_root_id.clone().unwrap_or_else(|| row.id.clone())),
            message_id: doc.message_id.clone(),
            list_id: doc.list_id.clone(),
            date: millis(&row.stored_at),
            size: doc.size,
            flags: flags(&row, has_attachments),
            known_flags: MESSAGE_FLAGS,
            collections: collections(&row),
            subject: doc.subject.clone(),
            participants: doc.participants.clone(),
            attachments: doc.attachments.clone(),
            parts: doc.parts.clone(),
            coverage: cov,
            size_version: Some(doc.size_version),
            warnings: doc.warnings,
        };
        writer::put(conn, &search)
    })();
    match result {
        Ok(_) => {
            conn.execute_batch("RELEASE search_hydrate")?;
            Ok(true)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO search_hydrate; RELEASE search_hydrate");
            Err(err.into())
        }
    }
}

pub fn forget(conn: &Connection, id: &str) -> Result<(), StoreError> {
    if crate::search_db::is_attached(conn) {
        writer::delete(conn, &SourceKey::message(id))?;
    } else {
        crate::search_db::mark_dirty(conn, id)?;
    }
    Ok(())
}

pub fn clear(conn: &Connection) -> Result<(), StoreError> {
    conn.execute_batch("DELETE FROM search_dirty")?;
    if crate::search_db::is_attached(conn) {
        thelemail_search::schema::clear(conn)?;
    }
    Ok(())
}

pub fn set_participants(
    conn: &Connection,
    id: &str,
    parties: &[IndexedParty],
) -> Result<(), StoreError> {
    let json = serde_json::to_string(parties).unwrap_or_else(|_| "[]".to_owned());
    conn.prepare_cached("UPDATE messages SET participants_json = ?2 WHERE id = ?1")?
        .execute(params![id, json])?;
    Ok(())
}
