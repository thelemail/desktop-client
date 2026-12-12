pub mod image;
pub mod kind;
pub mod pdf;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use sha2::{Digest, Sha256};
use thelemail_keystore::attframe::{self, DecryptedAttachmentHeader};
use thelemail_render::InlinePart;
use thelemail_store::attachments::{self as store, AttachmentHeader, MirrorAttachment};
use tokio::sync::Semaphore;

use crate::Core;
use crate::api::Call;
use crate::api::messages::{self, AttachmentDetail, BlobPointer};
use crate::mirror::{attachment_refs, now_iso};

const FETCH_CONCURRENCY: usize = 2;
const MEMORY_ENTRIES: usize = 3;
const MEMORY_BYTES: usize = 60 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttError {
    Locked,
    Network,
    NoKey,
    Damaged,
    Decrypt,
}

impl AttError {
    fn from_code(code: &str) -> Self {
        match code {
            "locked" => AttError::Locked,
            "network" => AttError::Network,
            "no_matching_key" => AttError::NoKey,
            "invalid_ciphertext" => AttError::Damaged,
            _ => AttError::Decrypt,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub filename: String,
    pub content_type: String,
    pub disposition: String,
    pub content_id: Option<String>,
    pub size: u64,
}

impl Header {
    pub fn is_inline(&self) -> bool {
        self.disposition.eq_ignore_ascii_case("inline")
    }

    pub fn is_calendar(&self) -> bool {
        let kind = self
            .content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        kind.eq_ignore_ascii_case("text/calendar")
            || kind.eq_ignore_ascii_case("application/ics")
            || self.filename.to_ascii_lowercase().ends_with(".ics")
    }

    fn from_frame(h: &DecryptedAttachmentHeader) -> Self {
        Self {
            filename: h.filename.clone(),
            content_type: h.content_type.clone(),
            disposition: h.disposition.clone(),
            content_id: h.content_id.clone(),
            size: h.plaintext_size as u64,
        }
    }

    fn to_store(&self) -> AttachmentHeader {
        AttachmentHeader {
            filename: self.filename.clone(),
            content_type: self.content_type.clone(),
            disposition: self.disposition.clone(),
            content_id: self.content_id.clone(),
            plaintext_size: self.size as i64,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub ordinal: i64,
    pub pointer: BlobPointer,
    pub is_inline: bool,
    pub header: Option<Header>,
}

impl Item {
    pub fn listed(&self) -> bool {
        !self.is_inline && !self.header.as_ref().is_some_and(Header::is_inline)
    }

    pub fn size(&self) -> u64 {
        match &self.header {
            Some(h) => h.size,
            None => self.pointer.size_bytes.max(0) as u64,
        }
    }

    fn from_detail(detail: &AttachmentDetail, mirrored: Option<&MirrorAttachment>) -> Self {
        Self {
            id: detail.id.clone(),
            ordinal: detail.ordinal,
            pointer: detail.pointer.clone(),
            is_inline: detail.is_inline,
            header: mirrored.and_then(header_of),
        }
    }

    fn from_mirror(m: &MirrorAttachment) -> Self {
        Self {
            id: m.id.clone(),
            ordinal: m.ordinal,
            pointer: BlobPointer {
                path: m.pointer_path.clone(),
                size_bytes: m.pointer_size,
                sha256: m.pointer_sha256.clone(),
                key_fingerprint: m.key_fingerprint.clone(),
            },
            is_inline: m.is_inline,
            header: header_of(m),
        }
    }
}

fn header_of(m: &MirrorAttachment) -> Option<Header> {
    m.header_loaded.then(|| Header {
        filename: m.filename.clone(),
        content_type: m.content_type.clone(),
        disposition: m.disposition.clone(),
        content_id: m.content_id.clone(),
        size: m.plaintext_size.max(0) as u64,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub header: Header,
    pub payload: Vec<u8>,
}

pub struct Attachments {
    memory: Mutex<VecDeque<(String, Arc<Frame>)>>,
    flights: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    permits: Semaphore,
}

impl Default for Attachments {
    fn default() -> Self {
        Self {
            memory: Mutex::new(VecDeque::new()),
            flights: Mutex::new(HashMap::new()),
            permits: Semaphore::new(FETCH_CONCURRENCY),
        }
    }
}

fn key(account_id: &str, attachment_id: &str) -> String {
    format!("{account_id}:{attachment_id}")
}

impl Attachments {
    fn remembered(&self, key: &str) -> Option<Arc<Frame>> {
        let mut memory = self.memory.lock().expect("attachment memory");
        let at = memory.iter().position(|(k, _)| k == key)?;
        let entry = memory.remove(at)?;
        let frame = entry.1.clone();
        memory.push_front(entry);
        Some(frame)
    }

    fn remember(&self, key: String, frame: Arc<Frame>) {
        if frame.payload.len() > MEMORY_BYTES {
            return;
        }
        let mut memory = self.memory.lock().expect("attachment memory");
        memory.retain(|(k, _)| *k != key);
        memory.push_front((key, frame));
        let mut total = 0;
        let mut keep = 0;
        for (_, frame) in memory.iter() {
            if keep == MEMORY_ENTRIES || total + frame.payload.len() > MEMORY_BYTES {
                break;
            }
            total += frame.payload.len();
            keep += 1;
        }
        memory.truncate(keep);
    }

    fn flight(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.flights
            .lock()
            .expect("attachment flights")
            .entry(key.to_owned())
            .or_default()
            .clone()
    }

    fn land(&self, key: &str) {
        let mut flights = self.flights.lock().expect("attachment flights");
        if flights.get(key).is_some_and(|f| Arc::strong_count(f) == 1) {
            flights.remove(key);
        }
    }

    pub fn forget(&self, account_id: &str) {
        let prefix = format!("{account_id}:");
        self.memory
            .lock()
            .expect("attachment memory")
            .retain(|(k, _)| !k.starts_with(&prefix));
    }

    pub fn forget_all(&self) {
        self.memory.lock().expect("attachment memory").clear();
    }
}

fn mirrored(core: &Core, account_id: &str, message_id: &str) -> Option<Vec<MirrorAttachment>> {
    core.mirror()
        .with_conn(account_id, |conn| {
            store::for_message(conn, message_id).map_err(|e| e.to_string())
        })
        .ok()
        .flatten()
}

fn remember_refs(core: &Core, account_id: &str, message_id: &str, details: &[AttachmentDetail]) {
    let refs = attachment_refs(details);
    let _ = core.mirror().with_conn(account_id, |conn| {
        store::put_refs_for_message(conn, message_id, &refs).map_err(|e| e.to_string())
    });
}

pub(crate) fn mirrored_item(
    core: &Core,
    account_id: &str,
    message_id: &str,
    attachment_id: &str,
) -> Option<Item> {
    mirrored(core, account_id, message_id)?
        .iter()
        .find(|m| m.id == attachment_id && !m.pointer_path.is_empty())
        .map(Item::from_mirror)
}

pub async fn list(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    known: &[AttachmentDetail],
    expected: bool,
) -> Result<Vec<Item>, AttError> {
    if !known.is_empty() {
        remember_refs(core, account_id, message_id, known);
        let rows = mirrored(core, account_id, message_id).unwrap_or_default();
        return Ok(known
            .iter()
            .map(|d| Item::from_detail(d, rows.iter().find(|m| m.id == d.id)))
            .collect());
    }
    if let Some(rows) = mirrored(core, account_id, message_id)
        && rows.iter().any(|m| !m.pointer_path.is_empty())
    {
        return Ok(rows.iter().map(Item::from_mirror).collect());
    }
    if !expected {
        return Ok(Vec::new());
    }
    let detail = messages::get(core.api(), account_id, message_id)
        .await
        .map_err(|_| AttError::Network)?;
    remember_refs(core, account_id, message_id, &detail.attachments);
    Ok(detail
        .attachments
        .iter()
        .map(|d| Item::from_detail(d, None))
        .collect())
}

pub async fn header(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    item: &Item,
) -> Result<Header, AttError> {
    match &item.header {
        Some(header) => Ok(header.clone()),
        None => frame(core, account_id, message_id, item)
            .await
            .map(|f| f.header.clone()),
    }
}

pub fn inline_cid(header: &Header) -> Option<String> {
    if !header.is_inline()
        || !header
            .content_type
            .to_ascii_lowercase()
            .starts_with("image/")
    {
        return None;
    }
    let cid = header.content_id.as_deref()?.trim();
    let cid = cid.strip_prefix('<').unwrap_or(cid);
    let cid = cid.strip_suffix('>').unwrap_or(cid);
    (!cid.is_empty()).then(|| cid.to_owned())
}

pub async fn inline_image(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    item: &Item,
) -> Result<Option<(String, InlinePart)>, AttError> {
    let header = header(core, account_id, message_id, item).await?;
    let Some(cid) = inline_cid(&header) else {
        return Ok(None);
    };
    let frame = frame(core, account_id, message_id, item).await?;
    Ok(Some((
        cid,
        InlinePart {
            mime_type: frame.header.content_type.clone(),
            data: frame.payload.clone(),
        },
    )))
}

pub async fn frame(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    item: &Item,
) -> Result<Arc<Frame>, AttError> {
    let key = key(account_id, &item.id);
    if let Some(frame) = core.attachments().remembered(&key) {
        return Ok(frame);
    }
    let flight = core.attachments().flight(&key);
    let result = {
        let _guard = flight.lock().await;
        load(core, account_id, message_id, item, &key).await
    };
    drop(flight);
    core.attachments().land(&key);
    result
}

async fn load(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    item: &Item,
    key: &str,
) -> Result<Arc<Frame>, AttError> {
    if let Some(frame) = core.attachments().remembered(key) {
        return Ok(frame);
    }
    if let Some(frame) = from_mirror(core, account_id, &item.id).await {
        let frame = Arc::new(frame);
        if item.header.is_none() {
            store_header(core, account_id, &item.id, &frame.header);
        }
        core.attachments().remember(key.to_owned(), frame.clone());
        return Ok(frame);
    }

    let _permit = core
        .attachments()
        .permits
        .acquire()
        .await
        .map_err(|_| AttError::Network)?;
    let plain = match fetch(core, account_id, &item.pointer).await {
        Err(AttError::Network) => {
            let fresh = refreshed_pointer(core, account_id, message_id, &item.id).await?;
            fetch(core, account_id, &fresh).await?
        }
        other => other?,
    };
    let frame = Arc::new(open_frame(&plain)?);

    let (core2, account, id) = (core.clone(), account_id.to_owned(), item.id.clone());
    let header = frame.header.to_store();
    let _ = tokio::task::spawn_blocking(move || {
        let now = now_iso();
        core2.mirror().with_conn(&account, |conn| {
            store::store_bytes(conn, &id, &plain, &now, store::BLOB_CACHE_BYTES)
                .and_then(|()| store::set_header(conn, &id, &header))
                .map_err(|e| e.to_string())
        })
    })
    .await;

    core.attachments().remember(key.to_owned(), frame.clone());
    Ok(frame)
}

fn open_frame(plain: &[u8]) -> Result<Frame, AttError> {
    let (header, payload) = attframe::parse(plain).map_err(|_| AttError::Damaged)?;
    if let Some(expected) = header.plaintext_sha256.as_deref() {
        let expected = base64::engine::general_purpose::STANDARD
            .decode(expected)
            .map_err(|_| AttError::Damaged)?;
        if Sha256::digest(&payload).as_slice() != expected.as_slice() {
            return Err(AttError::Damaged);
        }
    }
    Ok(Frame {
        header: Header::from_frame(&header),
        payload,
    })
}

async fn from_mirror(core: &Arc<Core>, account_id: &str, attachment_id: &str) -> Option<Frame> {
    let (core, account, id) = (
        core.clone(),
        account_id.to_owned(),
        attachment_id.to_owned(),
    );
    tokio::task::spawn_blocking(move || {
        let now = now_iso();
        let bytes = core
            .mirror()
            .with_conn(&account, |conn| {
                store::cached_bytes(conn, &id, &now).map_err(|e| e.to_string())
            })
            .ok()
            .flatten()?;
        open_frame(&bytes).ok()
    })
    .await
    .ok()
    .flatten()
}

fn store_header(core: &Core, account_id: &str, attachment_id: &str, header: &Header) {
    let header = header.to_store();
    let _ = core.mirror().with_conn(account_id, |conn| {
        store::set_header(conn, attachment_id, &header).map_err(|e| e.to_string())
    });
}

async fn refreshed_pointer(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    attachment_id: &str,
) -> Result<BlobPointer, AttError> {
    let detail = messages::get(core.api(), account_id, message_id)
        .await
        .map_err(|_| AttError::Network)?;
    remember_refs(core, account_id, message_id, &detail.attachments);
    detail
        .attachments
        .into_iter()
        .find(|a| a.id == attachment_id)
        .map(|a| a.pointer)
        .ok_or(AttError::Network)
}

async fn fetch(
    core: &Arc<Core>,
    account_id: &str,
    pointer: &BlobPointer,
) -> Result<Vec<u8>, AttError> {
    let path = pointer.path.as_str();
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(AttError::Network);
    }
    let url = core
        .net()
        .config()
        .api_base
        .join(path)
        .map_err(|_| AttError::Network)?;
    let resp = core
        .api()
        .send(account_id, Call::blob(url.to_string()))
        .await
        .map_err(|_| AttError::Network)?;
    let fingerprint = pointer
        .key_fingerprint
        .as_deref()
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .map(hex::encode);
    let (core, account) = (core.clone(), account_id.to_owned());
    tokio::task::spawn_blocking(move || {
        core.keystore()
            .decrypt_bytes(&account, &resp.body, fingerprint.as_deref())
            .map_err(AttError::from_code)
    })
    .await
    .map_err(|_| AttError::Decrypt)?
}

pub fn text(payload: &[u8]) -> String {
    let payload = payload.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(payload);
    String::from_utf8_lossy(payload).into_owned()
}

#[cfg(test)]
mod tests;
