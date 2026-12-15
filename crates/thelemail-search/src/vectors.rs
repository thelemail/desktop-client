use rusqlite::{Connection, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thelemail_embed::json::js_string;
use thelemail_embed::{DIMENSIONS, RECIPE, VECTOR_BYTES, from_half, utf16_len};

use crate::passages::{LocalPassage, LocalRef};

pub const VECTORS_VERSION: i64 = 1;
const MAX_LABEL: usize = 256;
const MAX_PARTS: f64 = 100_000.0;
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
const NORM_TOLERANCE: f64 = 0.01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorsError(pub &'static str);

impl std::fmt::Display for VectorsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "malformed vectors artifact: {}", self.0)
    }
}

impl std::error::Error for VectorsError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableRef {
    pub part: i64,
    pub start: i64,
    pub end: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortablePassage {
    pub field: i64,
    pub attachment_id: Option<String>,
    pub place: Option<String>,
    pub refs: Vec<PortableRef>,
    pub vector: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorsPayload {
    pub epoch: i64,
    pub parts: i64,
    pub digest: String,
    pub passages: Vec<PortablePassage>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPart {
    pub id: i64,
    pub field: i64,
    pub text: String,
}

pub fn local_parts(conn: &Connection, source: i64) -> rusqlite::Result<Vec<LocalPart>> {
    let fields = RECIPE
        .fields
        .iter()
        .map(|f| f.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    conn.prepare_cached(&format!(
        "SELECT id, field, text FROM search_parts WHERE source = ? AND field IN ({fields}) ORDER BY id"
    ))?
    .query_map([source], |r| {
        Ok(LocalPart {
            id: r.get(0)?,
            field: r.get(1)?,
            text: r.get(2)?,
        })
    })?
    .collect()
}

pub fn parts_digest<'a>(parts: impl IntoIterator<Item = (i64, &'a str)>) -> String {
    let mut json = String::from("[");
    for (i, (field, text)) in parts.into_iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push('[');
        json.push_str(&field.to_string());
        json.push(',');
        js_string(&mut json, text);
        json.push(']');
    }
    json.push(']');
    hex::encode(Sha256::digest(json.as_bytes()))
}

fn local_digest(parts: &[LocalPart]) -> String {
    parts_digest(parts.iter().map(|p| (p.field, p.text.as_str())))
}

pub fn read(
    conn: &Connection,
    epoch: i64,
    source: i64,
) -> rusqlite::Result<Option<VectorsPayload>> {
    let parts = local_parts(conn, source)?;
    let index: std::collections::HashMap<i64, i64> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id, i as i64))
        .collect();
    let mut passages: Vec<(i64, PortablePassage)> = conn
        .prepare_cached(
            "SELECT ordinal, field, attachment_id, place, vector FROM search_passages
             WHERE epoch = ? AND source = ? ORDER BY ordinal",
        )?
        .query_map(params![epoch, source], |r| {
            Ok((
                r.get(0)?,
                PortablePassage {
                    field: r.get(1)?,
                    attachment_id: r.get(2)?,
                    place: r.get(3)?,
                    refs: Vec::new(),
                    vector: r.get(4)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let refs: Vec<(i64, i64, i64, i64)> = conn
        .prepare_cached(
            "SELECT ordinal, part, start, end FROM search_passage_refs
             WHERE epoch = ? AND source = ? ORDER BY ordinal, part, start",
        )?
        .query_map(params![epoch, source], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (ordinal, part, start, end) in refs {
        let Some(&at) = index.get(&part) else {
            return Ok(None);
        };
        if let Some((_, p)) = passages.iter_mut().find(|(o, _)| *o == ordinal) {
            p.refs.push(PortableRef {
                part: at,
                start,
                end,
            });
        }
    }
    Ok(Some(VectorsPayload {
        epoch,
        parts: parts.len() as i64,
        digest: local_digest(&parts),
        passages: passages.into_iter().map(|(_, p)| p).collect(),
    }))
}

fn label_json(out: &mut String, label: &Option<String>) {
    match label {
        Some(s) => js_string(out, s),
        None => out.push_str("null"),
    }
}

pub fn encode(p: &VectorsPayload) -> Vec<u8> {
    let mut json = format!(
        "{{\"v\":{VECTORS_VERSION},\"e\":{},\"n\":{},\"h\":",
        p.epoch, p.parts
    );
    js_string(&mut json, &p.digest);
    json.push_str(",\"p\":[");
    for (i, x) in p.passages.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push('[');
        json.push_str(&x.field.to_string());
        json.push(',');
        label_json(&mut json, &x.attachment_id);
        json.push(',');
        label_json(&mut json, &x.place);
        json.push_str(",[");
        for (k, r) in x.refs.iter().enumerate() {
            if k > 0 {
                json.push(',');
            }
            json.push_str(&format!("[{},{},{}]", r.part, r.start, r.end));
        }
        json.push_str("]]");
    }
    json.push_str("]}");
    let mut out = Vec::with_capacity(4 + json.len() + p.passages.len() * VECTOR_BYTES);
    out.extend_from_slice(&(json.len() as u32).to_be_bytes());
    out.extend_from_slice(json.as_bytes());
    for x in &p.passages {
        out.extend_from_slice(&x.vector);
    }
    out
}

fn count(v: Option<&Value>, max: f64) -> Result<i64, VectorsError> {
    let n = v
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0 && n.abs() <= MAX_SAFE && *n >= 0.0 && *n <= max)
        .ok_or(VectorsError("number"))?;
    Ok(n as i64)
}

fn label(v: &Value) -> Result<Option<String>, VectorsError> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if utf16_len(s) <= MAX_LABEL => Ok(Some(s.clone())),
        _ => Err(VectorsError("label")),
    }
}

fn unit(bytes: &[u8]) -> Result<Vec<u8>, VectorsError> {
    let mut sum = 0.0f64;
    for d in 0..DIMENSIONS {
        let v = from_half(u16::from_le_bytes([bytes[d * 2], bytes[d * 2 + 1]])) as f64;
        if !v.is_finite() {
            return Err(VectorsError("vector"));
        }
        sum += v * v;
    }
    if (sum.sqrt() - 1.0).abs() > NORM_TOLERANCE {
        return Err(VectorsError("vector"));
    }
    Ok(bytes.to_vec())
}

fn digest(v: Option<&Value>) -> Result<String, VectorsError> {
    match v {
        Some(Value::String(s))
            if s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) =>
        {
            Ok(s.clone())
        }
        _ => Err(VectorsError("digest")),
    }
}

fn passage(entry: &Value, parts: i64, vector: &[u8]) -> Result<PortablePassage, VectorsError> {
    let entry = match entry {
        Value::Array(e) if e.len() == 4 && e[3].is_array() => e,
        _ => return Err(VectorsError("passage")),
    };
    let field = count(Some(&entry[0]), MAX_SAFE)?;
    if !RECIPE.fields.iter().any(|f| i64::from(*f) == field) {
        return Err(VectorsError("field"));
    }
    let mut refs = Vec::new();
    for r in entry[3].as_array().into_iter().flatten() {
        let r = match r {
            Value::Array(r) if r.len() == 3 => r,
            _ => return Err(VectorsError("ref")),
        };
        let part = count(Some(&r[0]), (parts - 1) as f64)?;
        let start = count(Some(&r[1]), MAX_SAFE)?;
        let end = count(Some(&r[2]), MAX_SAFE)?;
        if end < start {
            return Err(VectorsError("ref"));
        }
        refs.push(PortableRef { part, start, end });
    }
    Ok(PortablePassage {
        field,
        attachment_id: label(&entry[1])?,
        place: label(&entry[2])?,
        refs,
        vector: unit(vector)?,
    })
}

pub fn decode(bytes: &[u8]) -> Result<VectorsPayload, VectorsError> {
    if bytes.len() < 4 {
        return Err(VectorsError("short"));
    }
    let length = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if length > bytes.len() - 4 {
        return Err(VectorsError("short"));
    }
    let head = &bytes[4..4 + length];
    let text = std::str::from_utf8(head).map_err(|_| VectorsError("json"))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let wire: Value = serde_json::from_str(text).map_err(|_| VectorsError("json"))?;
    let Value::Object(wire) = wire else {
        return Err(VectorsError("version"));
    };
    if wire.get("v").and_then(Value::as_f64) != Some(VECTORS_VERSION as f64) {
        return Err(VectorsError("version"));
    }
    let epoch = count(wire.get("e"), MAX_SAFE)?;
    let parts = count(wire.get("n"), MAX_PARTS)?;
    let digest = digest(wire.get("h"))?;
    let list = match wire.get("p") {
        Some(Value::Array(list)) if list.len() <= RECIPE.max_passages => list,
        _ => return Err(VectorsError("passages")),
    };
    let body = &bytes[4 + length..];
    if body.len() != list.len() * VECTOR_BYTES {
        return Err(VectorsError("vectors"));
    }
    let passages = list
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            passage(
                entry,
                parts,
                &body[i * VECTOR_BYTES..(i + 1) * VECTOR_BYTES],
            )
        })
        .collect::<Result<_, _>>()?;
    Ok(VectorsPayload {
        epoch,
        parts,
        digest,
        passages,
    })
}

pub fn to_local(payload: &VectorsPayload, parts: &[LocalPart]) -> Option<Vec<LocalPassage>> {
    if payload.parts != parts.len() as i64 {
        return None;
    }
    let mut out = Vec::with_capacity(payload.passages.len());
    for p in &payload.passages {
        let mut refs = Vec::with_capacity(p.refs.len());
        for r in &p.refs {
            let part = usize::try_from(r.part).ok().and_then(|i| parts.get(i))?;
            if r.end > utf16_len(&part.text) as i64 {
                return None;
            }
            refs.push(LocalRef {
                part: part.id,
                start: r.start,
                end: r.end,
            });
        }
        out.push(LocalPassage {
            field: p.field,
            attachment_id: p.attachment_id.clone(),
            place: p.place.clone(),
            refs,
            vector: p.vector.clone(),
        });
    }
    Some(out)
}

pub fn usable(bytes: &[u8], epoch: i64, parts: &[LocalPart]) -> Option<Vec<LocalPassage>> {
    let decoded = decode(bytes).ok()?;
    if decoded.epoch != epoch || decoded.digest != local_digest(parts) {
        return None;
    }
    to_local(&decoded, parts)
}
