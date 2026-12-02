use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use thelemail_keystore::Keystore;
use thelemail_keystore::attframe::{self, AttHeader};
use thelemail_mime::RelatedPart;
use thelemail_render::{
    place_signature_images, sanitize_signature_html, signature_image_keys,
    unwrap_signature_sentinel,
};

use crate::Core;
use crate::api::signatures::{self, SignatureRecord, UpsertSignatureInput};
use crate::send::SendError;
use crate::send::keys::{KeyMaterial, encrypt_to, sender_key, sha256_b64};

const FALLBACK_TYPE: &str = "application/octet-stream";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignatureMode {
    #[default]
    Rich,
    Html,
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDocImage {
    pub object_key: String,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDoc {
    pub v: u8,
    pub mode: SignatureMode,
    pub source: String,
    pub body_html: String,
    pub images: Vec<SignatureDocImage>,
}

impl Default for SignatureDoc {
    fn default() -> Self {
        Self {
            v: 1,
            mode: SignatureMode::Rich,
            source: String::new(),
            body_html: String::new(),
            images: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenedSignature {
    Doc { doc: SignatureDoc, legacy: bool },
    Locked,
    Unreadable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    #[error("locked")]
    Locked,
    #[error("own key unconfirmed")]
    Unconfirmed,
    #[error("failed")]
    Failed,
}

impl From<SendError> for SignatureError {
    fn from(e: SendError) -> Self {
        match e {
            SendError::Locked { .. } => Self::Locked,
            SendError::AccountKeyUnverified | SendError::AccountKeyUnchecked => Self::Unconfirmed,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedImage {
    pub ciphertext: Vec<u8>,
    pub ciphertext_sha256: String,
    pub key_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedImage {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackedBody {
    pub body_html: Option<String>,
    pub related_parts: Vec<RelatedPart>,
}

fn clean(html: &str) -> String {
    sanitize_signature_html(html, true)
}

fn legacy_doc(body_html: &str) -> SignatureDoc {
    let html = clean(body_html);
    SignatureDoc {
        source: html.clone(),
        body_html: html,
        ..SignatureDoc::default()
    }
}

pub fn normalize(raw: &serde_json::Value) -> SignatureDoc {
    let Some(d) = raw.as_object() else {
        return legacy_doc("");
    };
    let mode = match d.get("mode").and_then(|m| m.as_str()) {
        Some("html") => SignatureMode::Html,
        Some("markdown") => SignatureMode::Markdown,
        _ => SignatureMode::Rich,
    };
    let body_html = d
        .get("bodyHtml")
        .and_then(|b| b.as_str())
        .map(clean)
        .unwrap_or_default();
    let images = d
        .get("images")
        .and_then(|i| i.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|i| {
                    Some(SignatureDocImage {
                        object_key: i.get("objectKey")?.as_str()?.to_owned(),
                        content_type: i.get("contentType")?.as_str()?.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    SignatureDoc {
        v: 1,
        mode,
        source: d
            .get("source")
            .and_then(|s| s.as_str())
            .map_or_else(|| body_html.clone(), str::to_owned),
        body_html,
        images,
    }
}

fn b64_hex(b64: &str) -> Option<String> {
    STANDARD.decode(b64).ok().map(hex::encode)
}

pub fn open_signature(
    ks: &Keystore,
    account_id: &str,
    record: &SignatureRecord,
) -> OpenedSignature {
    let Some(sealed) = record.sealed_body.as_deref().filter(|s| !s.is_empty()) else {
        return OpenedSignature::Doc {
            doc: legacy_doc(record.body_html.as_deref().unwrap_or("")),
            legacy: true,
        };
    };
    let Ok(ciphertext) = STANDARD.decode(sealed) else {
        return OpenedSignature::Unreadable;
    };
    let fingerprint = record.body_key_fingerprint.as_deref().and_then(b64_hex);
    match ks.decrypt_bytes(account_id, &ciphertext, fingerprint.as_deref()) {
        Ok(plain) => match serde_json::from_slice::<serde_json::Value>(&plain) {
            Ok(raw) => OpenedSignature::Doc {
                doc: normalize(&raw),
                legacy: false,
            },
            Err(_) => OpenedSignature::Unreadable,
        },
        Err("locked") => OpenedSignature::Locked,
        Err(_) => OpenedSignature::Unreadable,
    }
}

pub struct SealTarget<'a> {
    pub account_id: &'a str,
    pub alias_id: Option<&'a str>,
}

async fn seal_bytes(
    core: &Arc<Core>,
    target: SealTarget<'_>,
    plaintext: Vec<u8>,
) -> Result<(Vec<u8>, KeyMaterial), SignatureError> {
    let key = sender_key(core, target.account_id, target.alias_id).await?;
    let worker = core.clone();
    let account = target.account_id.to_owned();
    let armored = key.public_key_armored.clone();
    let ciphertext = tokio::task::spawn_blocking(move || {
        encrypt_to(worker.keystore(), &account, &plaintext, &armored)
    })
    .await
    .map_err(|_| SignatureError::Failed)??;
    Ok((ciphertext, key))
}

pub async fn seal_signature(
    core: &Arc<Core>,
    target: SealTarget<'_>,
    doc: &SignatureDoc,
    enabled: bool,
    append_on_reply: bool,
) -> Result<UpsertSignatureInput, SignatureError> {
    let plaintext = serde_json::to_vec(doc).map_err(|_| SignatureError::Failed)?;
    let (ciphertext, key) = seal_bytes(core, target, plaintext).await?;
    Ok(UpsertSignatureInput {
        sealed_body: STANDARD.encode(ciphertext),
        body_key_fingerprint: key.fingerprint_b64,
        enabled,
        append_on_reply,
    })
}

pub async fn seal_signature_image(
    core: &Arc<Core>,
    target: SealTarget<'_>,
    bytes: &[u8],
    filename: &str,
    content_type: &str,
) -> Result<SealedImage, SignatureError> {
    let framed = attframe::build(
        &AttHeader {
            v: 1,
            filename: filename.to_owned(),
            content_type: content_type.to_owned(),
            disposition: "inline".to_owned(),
            content_id: None,
            plaintext_size: 0,
            plaintext_sha256: None,
        },
        bytes,
    )
    .map_err(|_| SignatureError::Failed)?;
    let (ciphertext, key) = seal_bytes(core, target, framed).await?;
    Ok(SealedImage {
        ciphertext_sha256: sha256_b64(&ciphertext),
        ciphertext,
        key_fingerprint: key.fingerprint_b64,
    })
}

pub fn open_signature_image(
    ks: &Keystore,
    account_id: &str,
    ciphertext: &[u8],
) -> Result<OpenedImage, SignatureError> {
    let plain = ks
        .decrypt_bytes(account_id, ciphertext, None)
        .map_err(|code| {
            if code == "locked" {
                SignatureError::Locked
            } else {
                SignatureError::Failed
            }
        })?;
    let (header, payload) = attframe::parse(&plain).map_err(|_| SignatureError::Failed)?;
    Ok(OpenedImage {
        bytes: payload,
        content_type: header.content_type,
    })
}

fn base36(mut n: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_owned();
    }
    let mut out = Vec::new();
    while n > 0 {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

pub trait ImageSource {
    fn fetch(&mut self, object_key: &str) -> impl Future<Output = Option<OpenedImage>> + Send;
}

pub async fn pack_body_for_send(
    body_html: Option<&str>,
    now_ms: i64,
    source: &mut impl ImageSource,
) -> PackedBody {
    let Some(html) = body_html.filter(|h| !h.is_empty()) else {
        return PackedBody {
            body_html: body_html.map(str::to_owned),
            related_parts: Vec::new(),
        };
    };
    let stripped = unwrap_signature_sentinel(html);
    let stamp = base36(now_ms.max(0) as u64);
    let mut related_parts: Vec<RelatedPart> = Vec::new();
    let mut cids: HashMap<String, String> = HashMap::new();
    for key in signature_image_keys(&stripped) {
        let Some(image) = source.fetch(&key).await else {
            continue;
        };
        let cid = format!("sig-{}-{stamp}@thelemail.local", related_parts.len());
        related_parts.push(RelatedPart {
            content_id: cid.clone(),
            content_type: if image.content_type.is_empty() {
                FALLBACK_TYPE.to_owned()
            } else {
                image.content_type
            },
            bytes: image.bytes,
        });
        cids.insert(key, cid);
    }
    PackedBody {
        body_html: Some(place_signature_images(&stripped, |key| {
            cids.get(key).cloned()
        })),
        related_parts,
    }
}

pub struct SignatureImages {
    core: Arc<Core>,
    account_id: String,
    records: Option<Vec<(SignatureRecord, Option<SignatureDoc>)>>,
}

impl SignatureImages {
    pub fn new(core: &Arc<Core>, account_id: &str) -> Self {
        Self {
            core: core.clone(),
            account_id: account_id.to_owned(),
            records: None,
        }
    }

    async fn owner(&mut self, object_key: &str) -> Option<String> {
        if self.records.is_none() {
            let listed = signatures::list(self.core.api(), &self.account_id)
                .await
                .unwrap_or_default();
            let worker = self.core.clone();
            let account = self.account_id.clone();
            let opened = tokio::task::spawn_blocking(move || {
                listed
                    .into_iter()
                    .map(|r| {
                        let doc = match open_signature(worker.keystore(), &account, &r) {
                            OpenedSignature::Doc { doc, .. } => Some(doc),
                            _ => None,
                        };
                        (r, doc)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .ok()?;
            self.records = Some(opened);
        }
        let records = self.records.as_ref()?;
        records
            .iter()
            .find(|(_, doc)| {
                doc.as_ref()
                    .is_some_and(|d| d.images.iter().any(|i| i.object_key == object_key))
            })
            .or_else(|| {
                records.iter().find(|(_, doc)| {
                    doc.as_ref()
                        .is_some_and(|d| d.body_html.contains(object_key))
                })
            })
            .map(|(r, _)| r.address_id.clone())
    }
}

impl ImageSource for SignatureImages {
    async fn fetch(&mut self, object_key: &str) -> Option<OpenedImage> {
        let address_id = self.owner(object_key).await?;
        let ciphertext =
            signatures::image_content(self.core.api(), &self.account_id, &address_id, object_key)
                .await
                .ok()?;
        let worker = self.core.clone();
        let account = self.account_id.clone();
        tokio::task::spawn_blocking(move || {
            open_signature_image(worker.keystore(), &account, &ciphertext).ok()
        })
        .await
        .ok()?
    }
}
