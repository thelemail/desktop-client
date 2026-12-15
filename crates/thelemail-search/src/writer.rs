use rusqlite::{Connection, OptionalExtension, params};

use crate::analysis::{domain_of, filename_literals, list_key, literals};
use crate::text::normalize;
use crate::types::{
    Collection, CollectionType, PutResult, SearchDocument, SourceKey, SourceMetadata, field, role,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Existing {
    pub id: i64,
    pub content_rev: i64,
    pub metadata_rev: i64,
}

fn atomic<T>(conn: &Connection, f: impl FnOnce() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    conn.execute_batch("SAVEPOINT search_write")?;
    match f() {
        Ok(value) => {
            conn.execute_batch("RELEASE search_write")?;
            Ok(value)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK TO search_write; RELEASE search_write");
            Err(err)
        }
    }
}

pub fn find(conn: &Connection, key: &SourceKey) -> rusqlite::Result<Option<Existing>> {
    conn.prepare_cached(
        "SELECT id, content_rev, metadata_rev FROM search_sources WHERE kind = ? AND source_id = ?",
    )?
    .query_row(params![key.kind, key.source_id], |r| {
        Ok(Existing {
            id: r.get(0)?,
            content_rev: r.get(1)?,
            metadata_rev: r.get(2)?,
        })
    })
    .optional()
}

fn current_metadata(
    conn: &Connection,
    id: i64,
    metadata_revision: i64,
) -> rusqlite::Result<SourceMetadata> {
    let (thread_id, date, flags, known_flags) = conn
        .prepare_cached(
            "SELECT thread_id, date, flags, known_flags FROM search_sources WHERE id = ?",
        )?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    let collections = conn
        .prepare_cached("SELECT collection_id, type FROM search_collections WHERE source = ?")?
        .query_map([id], |r| {
            let kind: i64 = r.get(1)?;
            Ok(Collection {
                id: r.get(0)?,
                kind: if kind == CollectionType::Label.code() {
                    CollectionType::Label
                } else {
                    CollectionType::Folder
                },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(SourceMetadata {
        metadata_revision,
        thread_id,
        date,
        flags,
        known_flags,
        collections,
    })
}

fn ids(conn: &Connection, sql: &str, source: i64) -> rusqlite::Result<Vec<i64>> {
    conn.prepare_cached(sql)?
        .query_map([source], |r| r.get(0))?
        .collect()
}

const KEPT_TEXT: &str = "SELECT p.id FROM search_parts p JOIN search_sources s ON s.id = p.source
    WHERE p.source = ?1 AND p.field = 6 AND EXISTS (
      SELECT 1 FROM search_attachment_queue q
      WHERE q.source_id = s.source_id AND q.attachment_id = p.attachment_id)";

fn drop_part(conn: &Connection, part: i64) -> rusqlite::Result<()> {
    for literal in ids(conn, "SELECT id FROM search_literals WHERE part = ?", part)? {
        conn.prepare_cached("DELETE FROM search_literals_fts WHERE rowid = ?")?
            .execute([literal])?;
        conn.prepare_cached("DELETE FROM search_literals WHERE id = ?")?
            .execute([literal])?;
    }
    conn.prepare_cached("DELETE FROM search_parts_fts WHERE rowid = ?")?
        .execute([part])?;
    conn.prepare_cached("DELETE FROM search_parts WHERE id = ?")?
        .execute([part])?;
    Ok(())
}

fn clear_content(conn: &Connection, id: i64, keep_text: bool) -> rusqlite::Result<()> {
    let kept = if keep_text {
        ids(conn, KEPT_TEXT, id)?
    } else {
        Vec::new()
    };
    for part in ids(conn, "SELECT id FROM search_parts WHERE source = ?", id)? {
        if !kept.contains(&part) {
            drop_part(conn, part)?;
        }
    }
    for rowid in ids(
        conn,
        "SELECT id FROM search_literals WHERE source = ? AND part IS NULL",
        id,
    )? {
        conn.prepare_cached("DELETE FROM search_literals_fts WHERE rowid = ?")?
            .execute([rowid])?;
        conn.prepare_cached("DELETE FROM search_literals WHERE id = ?")?
            .execute([rowid])?;
    }
    for table in [
        "search_participants",
        "search_attachments",
        "search_coverage",
    ] {
        conn.prepare_cached(&format!("DELETE FROM {table} WHERE source = ?"))?
            .execute([id])?;
    }
    crate::passages::clear_source(conn, id)
}

fn write_collections(
    conn: &Connection,
    id: i64,
    collections: &[Collection],
) -> rusqlite::Result<()> {
    conn.prepare_cached("DELETE FROM search_collections WHERE source = ?")?
        .execute([id])?;
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO search_collections (source, collection_id, type) VALUES (?, ?, ?)",
    )?;
    for c in collections {
        insert.execute(params![id, c.id, c.kind.code()])?;
    }
    Ok(())
}

fn add_part(
    conn: &Connection,
    id: i64,
    field: i64,
    text: &str,
    attachment_id: Option<&str>,
    locator: Option<i64>,
    place: Option<&str>,
) -> rusqlite::Result<i64> {
    conn.prepare_cached(
        "INSERT INTO search_parts (source, field, attachment_id, locator, place, text) VALUES (?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![id, field, attachment_id, locator, place, text])?;
    let part = conn.last_insert_rowid();
    conn.prepare_cached("INSERT INTO search_parts_fts (rowid, body) VALUES (?, ?)")?
        .execute(params![part, normalize(text).as_ref()])?;
    Ok(part)
}

fn add_literals<I: IntoIterator<Item = String>>(
    conn: &Connection,
    id: i64,
    field: i64,
    part: Option<i64>,
    values: I,
) -> rusqlite::Result<()> {
    for value in values {
        conn.prepare_cached("INSERT INTO search_literals (source, part, field) VALUES (?, ?, ?)")?
            .execute(params![id, part, field])?;
        let rowid = conn.last_insert_rowid();
        conn.prepare_cached("INSERT INTO search_literals_fts (rowid, body) VALUES (?, ?)")?
            .execute(params![rowid, value])?;
    }
    Ok(())
}

fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

fn write_content(
    conn: &Connection,
    id: i64,
    doc: &SearchDocument,
    collections: &[Collection],
) -> rusqlite::Result<()> {
    if let Some(subject) = doc.subject.as_deref().filter(|s| !s.is_empty()) {
        let part = add_part(conn, id, field::SUBJECT, subject, None, None, None)?;
        add_literals(conn, id, field::SUBJECT, Some(part), literals(subject))?;
    }
    for p in &doc.participants {
        let address = normalize(&p.address).to_lowercase();
        conn.prepare_cached("INSERT INTO search_participants (source, role, name, address, domain) VALUES (?, ?, ?, ?, ?)")?
            .execute(params![id, p.role, p.name, address, domain_of(&address)])?;
        if p.role == role::DELIVERED_TO {
            continue;
        }
        let text = if p.name.is_empty() {
            p.address.clone()
        } else {
            format!("{} {}", p.name, p.address)
        };
        let part = add_part(
            conn,
            id,
            field::PARTICIPANT,
            &text,
            None,
            Some(p.role),
            None,
        )?;
        let values = unique(std::iter::once(address).chain(literals(&text)));
        add_literals(conn, id, field::PARTICIPANT, Some(part), values)?;
    }
    for a in &doc.attachments {
        conn.prepare_cached(
            "INSERT OR REPLACE INTO search_attachments (source, attachment_id, filename, mime, size, inline) VALUES (?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![id, a.attachment_id, a.filename, a.mime, a.size, a.inline])?;
        let part = add_part(
            conn,
            id,
            field::ATTACHMENT_NAME,
            &a.filename,
            Some(&a.attachment_id),
            None,
            None,
        )?;
        add_literals(
            conn,
            id,
            field::ATTACHMENT_NAME,
            Some(part),
            filename_literals(&a.filename),
        )?;
    }
    for p in &doc.parts {
        if p.text.is_empty() {
            continue;
        }
        let part = add_part(
            conn,
            id,
            p.field,
            &p.text,
            p.attachment_id.as_deref(),
            p.locator,
            p.place.as_deref(),
        )?;
        add_literals(conn, id, p.field, Some(part), literals(&p.text))?;
    }
    if let Some(message_id) = &doc.message_id {
        add_literals(conn, id, field::IDENTIFIER, None, [message_id.clone()])?;
    }
    for (dimension, state) in &doc.coverage {
        conn.prepare_cached(
            "INSERT OR REPLACE INTO search_coverage (source, dimension, state) VALUES (?, ?, ?)",
        )?
        .execute(params![id, dimension, state])?;
    }
    write_collections(conn, id, collections)
}

pub fn put(conn: &Connection, doc: &SearchDocument) -> rusqlite::Result<PutResult> {
    atomic(conn, || {
        let key = SourceKey {
            kind: doc.kind,
            source_id: doc.source_id.clone(),
        };
        let list = doc
            .list_id
            .as_deref()
            .filter(|l| !l.is_empty())
            .map(list_key);
        let Some(existing) = find(conn, &key)? else {
            conn.prepare_cached(
                "INSERT INTO search_sources (kind, source_id, content_rev, metadata_rev, thread_id, message_id, list_id, date, size, flags, known_flags, size_version, warnings)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(params![
                doc.kind,
                doc.source_id,
                doc.content_revision,
                doc.metadata_revision,
                doc.thread_id,
                doc.message_id,
                list,
                doc.date,
                doc.size,
                doc.flags,
                doc.known_flags,
                doc.size_version.unwrap_or(0),
                doc.warnings,
            ])?;
            let id = conn.last_insert_rowid();
            write_content(conn, id, doc, &doc.collections)?;
            return Ok(PutResult::Inserted);
        };
        if doc.content_revision < existing.content_rev {
            return Ok(PutResult::Stale);
        }
        let incoming = SourceMetadata {
            metadata_revision: doc.metadata_revision,
            thread_id: doc.thread_id.clone(),
            date: doc.date,
            flags: doc.flags,
            known_flags: doc.known_flags,
            collections: doc.collections.clone(),
        };
        if doc.content_revision == existing.content_rev {
            if doc.metadata_revision <= existing.metadata_rev {
                return Ok(PutResult::Unchanged);
            }
            apply_metadata(conn, existing.id, &incoming)?;
            return Ok(PutResult::Metadata);
        }
        let meta = if doc.metadata_revision >= existing.metadata_rev {
            incoming
        } else {
            current_metadata(conn, existing.id, existing.metadata_rev)?
        };
        clear_content(conn, existing.id, true)?;
        conn.prepare_cached(
            "UPDATE search_sources SET content_rev = ?, metadata_rev = ?, thread_id = ?, message_id = ?, list_id = ?, date = ?, size = ?, flags = ?, known_flags = ?, size_version = ?, warnings = ?
             WHERE id = ?",
        )?
        .execute(params![
            doc.content_revision,
            meta.metadata_revision,
            meta.thread_id,
            doc.message_id,
            list,
            meta.date,
            doc.size,
            meta.flags,
            meta.known_flags,
            doc.size_version.unwrap_or(0),
            doc.warnings,
            existing.id,
        ])?;
        write_content(conn, existing.id, doc, &meta.collections)?;
        Ok(PutResult::Replaced)
    })
}

fn apply_metadata(conn: &Connection, id: i64, meta: &SourceMetadata) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE search_sources SET metadata_rev = ?, thread_id = ?, date = ?, flags = ?, known_flags = ? WHERE id = ?",
    )?
    .execute(params![meta.metadata_revision, meta.thread_id, meta.date, meta.flags, meta.known_flags, id])?;
    write_collections(conn, id, &meta.collections)
}

pub fn update_metadata(
    conn: &Connection,
    key: &SourceKey,
    meta: &SourceMetadata,
) -> rusqlite::Result<PutResult> {
    atomic(conn, || {
        let Some(existing) = find(conn, key)? else {
            return Ok(PutResult::Stale);
        };
        if meta.metadata_revision <= existing.metadata_rev {
            return Ok(PutResult::Unchanged);
        }
        apply_metadata(conn, existing.id, meta)?;
        Ok(PutResult::Metadata)
    })
}

pub fn put_attachment_text(
    conn: &Connection,
    key: &SourceKey,
    attachment_id: &str,
    parts: &[(String, String)],
) -> rusqlite::Result<bool> {
    atomic(conn, || {
        let Some(existing) = find(conn, key)? else {
            return Ok(false);
        };
        let old: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM search_parts WHERE source = ? AND field = ? AND attachment_id = ?
                 AND (place IS NULL OR place NOT LIKE 'ocr:%')",
            )?
            .query_map(
                params![existing.id, field::ATTACHMENT_TEXT, attachment_id],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        for part in old {
            drop_part(conn, part)?;
        }
        crate::passages::clear_source(conn, existing.id)?;
        for (locator, (place, text)) in parts.iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let part = add_part(
                conn,
                existing.id,
                field::ATTACHMENT_TEXT,
                text,
                Some(attachment_id),
                Some(locator as i64),
                Some(place),
            )?;
            add_literals(
                conn,
                existing.id,
                field::ATTACHMENT_TEXT,
                Some(part),
                literals(text),
            )?;
        }
        Ok(true)
    })
}

pub fn put_ocr_text(
    conn: &Connection,
    key: &SourceKey,
    attachment_id: &str,
    place: &str,
    locator: i64,
    text: &str,
) -> rusqlite::Result<bool> {
    atomic(conn, || {
        let Some(existing) = find(conn, key)? else {
            return Ok(false);
        };
        let old: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM search_parts WHERE source = ? AND field = ? AND attachment_id = ? AND place = ?",
            )?
            .query_map(
                params![existing.id, field::ATTACHMENT_TEXT, attachment_id, place],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        for part in old {
            drop_part(conn, part)?;
        }
        crate::passages::clear_source(conn, existing.id)?;
        if text.is_empty() {
            return Ok(true);
        }
        let part = add_part(
            conn,
            existing.id,
            field::ATTACHMENT_TEXT,
            text,
            Some(attachment_id),
            Some(locator),
            Some(place),
        )?;
        add_literals(
            conn,
            existing.id,
            field::ATTACHMENT_TEXT,
            Some(part),
            literals(text),
        )?;
        Ok(true)
    })
}

pub fn clear_ocr_text(
    conn: &Connection,
    key: &SourceKey,
    attachment_id: &str,
) -> rusqlite::Result<()> {
    atomic(conn, || {
        let Some(existing) = find(conn, key)? else {
            return Ok(());
        };
        let old: Vec<i64> = conn
            .prepare_cached(
                "SELECT id FROM search_parts WHERE source = ? AND field = ? AND attachment_id = ? AND place LIKE 'ocr:%'",
            )?
            .query_map(
                params![existing.id, field::ATTACHMENT_TEXT, attachment_id],
                |r| r.get(0),
            )?
            .collect::<rusqlite::Result<_>>()?;
        if old.is_empty() {
            return Ok(());
        }
        for part in old {
            drop_part(conn, part)?;
        }
        crate::passages::clear_source(conn, existing.id)
    })
}

pub fn clear_coverage(conn: &Connection, key: &SourceKey, dimension: i64) -> rusqlite::Result<()> {
    if let Some(existing) = find(conn, key)? {
        conn.prepare_cached("DELETE FROM search_coverage WHERE source = ? AND dimension = ?")?
            .execute(params![existing.id, dimension])?;
    }
    Ok(())
}

pub fn set_coverage(
    conn: &Connection,
    key: &SourceKey,
    dimension: i64,
    state: i64,
) -> rusqlite::Result<bool> {
    let Some(existing) = find(conn, key)? else {
        return Ok(false);
    };
    conn.prepare_cached(
        "INSERT OR REPLACE INTO search_coverage (source, dimension, state) VALUES (?, ?, ?)",
    )?
    .execute(params![existing.id, dimension, state])?;
    Ok(true)
}

pub fn delete(conn: &Connection, key: &SourceKey) -> rusqlite::Result<Option<i64>> {
    atomic(conn, || {
        let Some(existing) = find(conn, key)? else {
            return Ok(None);
        };
        clear_content(conn, existing.id, false)?;
        conn.prepare_cached("DELETE FROM search_collections WHERE source = ?")?
            .execute([existing.id])?;
        conn.prepare_cached("DELETE FROM search_sources WHERE id = ?")?
            .execute([existing.id])?;
        if key.kind == crate::types::kind::MESSAGE {
            conn.prepare_cached("DELETE FROM search_attachment_queue WHERE source_id = ?")?
                .execute([&key.source_id])?;
        }
        Ok(Some(existing.id))
    })
}
