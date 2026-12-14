use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::attachments::FILE_EXTRACTOR_EPOCH;
use crate::types::{Attachment, Part, Participant, coverage, dimension, field, kind};

pub const DOCUMENT_VERSION: i64 = 1;
pub const EXTRACTOR_EPOCH: i64 = 1;
pub const DOCUMENT_EPOCH: i64 = EXTRACTOR_EPOCH * 1000 + FILE_EXTRACTOR_EPOCH;

const MAX_ITEMS: usize = 100_000;
const MAX_TEXT: usize = 8 << 20;
const MAX_ID: usize = 512;
const MAX_SAFE: i64 = (1 << 53) - 1;

const SKIPPED_FIELDS: [i64; 3] = [field::SUBJECT, field::PARTICIPANT, field::ATTACHMENT_NAME];
const FIELDS: [i64; 5] = [
    field::BODY,
    field::QUOTED,
    field::ATTACHMENT_TEXT,
    field::IDENTIFIER,
    field::SIGNATURE,
];

pub const SETTLED_ATTACHMENT: [i64; 6] = [
    coverage::COMPLETE,
    coverage::PARTIAL,
    coverage::PASSWORD_REQUIRED,
    coverage::UNSUPPORTED,
    coverage::RESOURCE_LIMITED,
    coverage::FAILED,
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachmentState {
    pub attachment_id: String,
    pub state: i64,
    pub epoch: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPayload {
    pub extractor_epoch: i64,
    pub size: i64,
    pub size_version: i64,
    pub warnings: i64,
    pub message_id: Option<String>,
    pub list_id: Option<String>,
    pub subject: Option<String>,
    pub participants: Vec<Participant>,
    pub attachments: Vec<Attachment>,
    pub parts: Vec<Part>,
    pub attachment_states: Vec<AttachmentState>,
    pub body: i64,
    pub attachment_metadata: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentError(pub &'static str);

impl std::fmt::Display for DocumentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "document: {}", self.0)
    }
}

impl std::error::Error for DocumentError {}

type WirePart<'a> = (i64, &'a str, Option<&'a str>, Option<i64>, Option<&'a str>);

#[derive(Serialize)]
struct Wire<'a> {
    v: i64,
    e: i64,
    s: i64,
    sv: i64,
    w: i64,
    m: Option<&'a str>,
    l: Option<&'a str>,
    j: Option<&'a str>,
    p: Vec<(i64, &'a str, &'a str)>,
    a: Vec<(&'a str, &'a str, &'a str, i64, u8)>,
    t: Vec<WirePart<'a>>,
    q: Vec<(&'a str, i64, i64)>,
    b: i64,
    am: Option<i64>,
}

pub fn encode(d: &DocumentPayload) -> Vec<u8> {
    let wire = Wire {
        v: DOCUMENT_VERSION,
        e: d.extractor_epoch,
        s: d.size,
        sv: d.size_version,
        w: d.warnings,
        m: d.message_id.as_deref(),
        l: d.list_id.as_deref(),
        j: d.subject.as_deref(),
        p: d.participants
            .iter()
            .map(|p| (p.role, p.name.as_str(), p.address.as_str()))
            .collect(),
        a: d.attachments
            .iter()
            .map(|a| {
                (
                    a.attachment_id.as_str(),
                    a.filename.as_str(),
                    a.mime.as_str(),
                    a.size,
                    u8::from(a.inline),
                )
            })
            .collect(),
        t: d.parts
            .iter()
            .map(|p| {
                (
                    p.field,
                    p.text.as_str(),
                    p.attachment_id.as_deref(),
                    p.locator,
                    p.place.as_deref(),
                )
            })
            .collect(),
        q: d.attachment_states
            .iter()
            .map(|a| (a.attachment_id.as_str(), a.state, a.epoch))
            .collect(),
        b: d.body,
        am: d.attachment_metadata,
    };
    serde_json::to_vec(&wire).unwrap_or_default()
}

fn fail<T>(what: &'static str) -> Result<T, DocumentError> {
    Err(DocumentError(what))
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn int_in(v: Option<&Value>, what: &'static str, min: i64, max: i64) -> Result<i64, DocumentError> {
    let n = match v {
        Some(Value::Number(n)) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i,
            (None, Some(f)) if f.fract() == 0.0 && f.abs() <= MAX_SAFE as f64 => f as i64,
            _ => return fail(what),
        },
        _ => return fail(what),
    };
    if !(-MAX_SAFE..=MAX_SAFE).contains(&n) || n < min || n > max {
        return fail(what);
    }
    Ok(n)
}

fn int(v: Option<&Value>, what: &'static str) -> Result<i64, DocumentError> {
    int_in(v, what, 0, MAX_SAFE)
}

fn string(v: Option<&Value>, what: &'static str, max: usize) -> Result<String, DocumentError> {
    match v {
        Some(Value::String(s)) if units(s) <= max => Ok(s.clone()),
        _ => fail(what),
    }
}

fn string_or_null(
    v: Option<&Value>,
    what: &'static str,
    max: usize,
) -> Result<Option<String>, DocumentError> {
    match v {
        Some(Value::Null) => Ok(None),
        other => string(other, what, max).map(Some),
    }
}

fn list<'v>(v: Option<&'v Value>, what: &'static str) -> Result<&'v [Value], DocumentError> {
    match v {
        Some(Value::Array(items)) if items.len() <= MAX_ITEMS => Ok(items),
        _ => fail(what),
    }
}

fn tuple<'v>(v: &'v Value, n: usize, what: &'static str) -> Result<&'v [Value], DocumentError> {
    match v {
        Value::Array(items) if items.len() == n => Ok(items),
        _ => fail(what),
    }
}

fn coverage_of(v: Option<&Value>, what: &'static str) -> Result<i64, DocumentError> {
    let n = int(v, what)?;
    if !(coverage::PENDING..=coverage::TIMEOUT).contains(&n) {
        return fail(what);
    }
    Ok(n)
}

pub fn decode(bytes: &[u8]) -> Result<DocumentPayload, DocumentError> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| DocumentError("json"))?;
    let raw: Value = serde_json::from_str(text).map_err(|_| DocumentError("json"))?;
    let Value::Object(w) = raw else {
        return fail("shape");
    };
    match w.get("v") {
        Some(Value::Number(n)) if n.as_f64() == Some(DOCUMENT_VERSION as f64) => {}
        _ => return fail("version"),
    }
    let extractor_epoch = int(w.get("e"), "epoch")?;
    if extractor_epoch != EXTRACTOR_EPOCH {
        return fail("epoch");
    }
    let mut participants = Vec::new();
    for p in list(w.get("p"), "participants")? {
        let t = tuple(p, 3, "participant")?;
        let role = int(t.first(), "role")?;
        if !(1..=7).contains(&role) {
            return fail("role");
        }
        participants.push(Participant {
            role,
            name: string(t.get(1), "name", MAX_ID)?,
            address: string(t.get(2), "address", MAX_ID)?,
        });
    }
    let mut attachments: Vec<Attachment> = Vec::new();
    for a in list(w.get("a"), "attachments")? {
        let t = tuple(a, 5, "attachment")?;
        let attachment_id = string(t.first(), "attachment id", MAX_ID)?;
        let filename = string(t.get(1), "filename", MAX_ID)?;
        let mime = string(t.get(2), "mime", MAX_ID)?;
        let size = int(t.get(3), "size")?;
        let inline = int_in(t.get(4), "inline", 0, 1)? == 1;
        attachments.push(Attachment {
            attachment_id,
            filename,
            mime,
            size,
            inline,
        });
    }
    let ids: std::collections::HashSet<&str> = attachments
        .iter()
        .map(|a| a.attachment_id.as_str())
        .collect();
    if ids.len() != attachments.len() {
        return fail("duplicate attachment");
    }
    let mut text_units = 0usize;
    let mut parts = Vec::new();
    for p in list(w.get("t"), "parts")? {
        let t = tuple(p, 5, "part")?;
        let f = int(t.first(), "field")?;
        if !FIELDS.contains(&f) {
            return fail("field");
        }
        let text = string(t.get(1), "text", MAX_TEXT)?;
        text_units += units(&text);
        if text_units > MAX_TEXT {
            return fail("text");
        }
        let attachment_id = string_or_null(t.get(2), "part attachment", MAX_ID)?;
        if let Some(aid) = &attachment_id
            && !ids.contains(aid.as_str())
        {
            return fail("part attachment");
        }
        let locator = match t.get(3) {
            Some(Value::Null) => None,
            other => Some(int(other, "locator")?),
        };
        let place = string_or_null(t.get(4), "place", MAX_ID)?;
        parts.push(Part {
            field: f,
            text,
            attachment_id,
            locator,
            place,
        });
    }
    let mut seen = std::collections::HashSet::new();
    let mut attachment_states = Vec::new();
    for q in list(w.get("q"), "attachment states")? {
        let t = tuple(q, 3, "attachment state")?;
        let id = string(t.first(), "attachment state id", MAX_ID)?;
        if !ids.contains(id.as_str()) || seen.contains(&id) {
            return fail("attachment state id");
        }
        seen.insert(id.clone());
        let state = coverage_of(t.get(1), "attachment state")?;
        let epoch = int(t.get(2), "attachment epoch")?;
        if state != coverage::PENDING && !SETTLED_ATTACHMENT.contains(&state) {
            return fail("attachment state");
        }
        if epoch > FILE_EXTRACTOR_EPOCH {
            return fail("attachment epoch");
        }
        let current = epoch >= FILE_EXTRACTOR_EPOCH;
        attachment_states.push(AttachmentState {
            attachment_id: id,
            state: if current { state } else { coverage::PENDING },
            epoch: if current { epoch } else { 0 },
        });
    }
    let body = coverage_of(w.get("b"), "body")?;
    if body != coverage::COMPLETE {
        return fail("body");
    }
    let size = int(w.get("s"), "size")?;
    let size_version = int(w.get("sv"), "size version")?;
    let warnings = int(w.get("w"), "warnings")?;
    let message_id = string_or_null(w.get("m"), "message id", MAX_ID)?;
    let list_id = string_or_null(w.get("l"), "list id", MAX_ID)?;
    let subject = string_or_null(w.get("j"), "subject", MAX_TEXT)?;
    let attachment_metadata = match w.get("am") {
        Some(Value::Null) => None,
        other => Some(coverage_of(other, "attachment metadata")?),
    };
    Ok(DocumentPayload {
        extractor_epoch,
        size,
        size_version,
        warnings,
        message_id,
        list_id,
        subject,
        participants,
        attachments,
        parts,
        attachment_states,
        body,
        attachment_metadata,
    })
}

pub fn read(conn: &Connection, source_id: &str) -> rusqlite::Result<Option<DocumentPayload>> {
    type Head = (i64, i64, Option<String>, Option<String>, i64, i64, i64);
    let head: Option<Head> = conn
        .prepare_cached(
            "SELECT id, content_rev, message_id, list_id, size, size_version, warnings
             FROM search_sources WHERE kind = ? AND source_id = ?",
        )?
        .query_row(params![kind::MESSAGE, source_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .optional()?;
    let Some((id, content_rev, message_id, list_id, size, size_version, warnings)) = head else {
        return Ok(None);
    };
    let cov: Vec<(i64, i64)> = conn
        .prepare_cached("SELECT dimension, state FROM search_coverage WHERE source = ?")?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let of = |d: i64| cov.iter().find(|(dim, _)| *dim == d).map(|(_, s)| *s);
    let Some(body) = of(dimension::BODY) else {
        return Ok(None);
    };
    let subject: Option<String> = conn
        .prepare_cached(
            "SELECT text FROM search_parts WHERE source = ? AND field = ? ORDER BY id LIMIT 1",
        )?
        .query_row(params![id, field::SUBJECT], |r| r.get(0))
        .optional()?;
    let participants = conn
        .prepare_cached(
            "SELECT role, name, address FROM search_participants WHERE source = ? ORDER BY rowid",
        )?
        .query_map([id], |r| {
            Ok(Participant {
                role: r.get(0)?,
                name: r.get(1)?,
                address: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let attachments = conn
        .prepare_cached(
            "SELECT attachment_id, filename, mime, size, inline FROM search_attachments
             WHERE source = ? ORDER BY attachment_id",
        )?
        .query_map([id], |r| {
            Ok(Attachment {
                attachment_id: r.get(0)?,
                filename: r.get(1)?,
                mime: r.get(2)?,
                size: r.get(3)?,
                inline: r.get::<_, i64>(4)? != 0,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let parts = conn
        .prepare_cached(&format!(
            "SELECT field, text, attachment_id, locator, place FROM search_parts
             WHERE source = ? AND field NOT IN ({}, {}, {}) ORDER BY id",
            SKIPPED_FIELDS[0], SKIPPED_FIELDS[1], SKIPPED_FIELDS[2]
        ))?
        .query_map([id], |r| {
            Ok(Part {
                field: r.get(0)?,
                text: r.get(1)?,
                attachment_id: r.get(2)?,
                locator: r.get(3)?,
                place: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let attachment_states = conn
        .prepare_cached(
            "SELECT attachment_id, state, epoch FROM search_attachment_queue
             WHERE source_id = ? AND content_rev = ? ORDER BY attachment_id",
        )?
        .query_map(params![source_id, content_rev], |r| {
            let state: i64 = r.get(1)?;
            let epoch: i64 = r.get(2)?;
            let settled = SETTLED_ATTACHMENT.contains(&state);
            Ok(AttachmentState {
                attachment_id: r.get(0)?,
                state: if settled { state } else { coverage::PENDING },
                epoch: if settled { epoch } else { 0 },
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some(DocumentPayload {
        extractor_epoch: EXTRACTOR_EPOCH,
        size,
        size_version,
        warnings,
        message_id,
        list_id,
        subject,
        participants,
        attachments,
        parts,
        attachment_states,
        body,
        attachment_metadata: of(dimension::ATTACHMENT_METADATA),
    }))
}
