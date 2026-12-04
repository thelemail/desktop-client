use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::StreamExt;
use futures_util::stream;
use thelemail_render::{has_renderable_html, host_signature_images, unhosted_image_sources};
use tokio_util::sync::CancellationToken;

use crate::Core;
use crate::api::messages::fetch_remote_images;
use crate::api::signatures::{self, CommitImage, ImageUploadRequest, SignatureRecord};
use crate::api::{ApiError, PutError};
use crate::compose::signature::{
    OpenedImage, OpenedSignature, SealTarget, SignatureDoc, SignatureDocImage, SignatureError,
    SignatureMode, open_signature, open_signature_image, seal_signature, seal_signature_image,
};

pub const ACCEPTED_IMAGE_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/gif", "image/webp"];
pub const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEALED_IMAGE_BYTES: usize = 2_162_688;
const MAX_REMOTE_FETCH: usize = 20;
const CONCURRENCY: usize = 4;
const IMAGE_LIST_TYPE: &str = "application/octet-stream";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Doc(SignatureDoc),
    Locked,
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditableSignature {
    pub address_id: String,
    pub opened: Opened,
    pub enabled: bool,
    pub append_on_reply: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditableSignatures {
    pub list: Vec<EditableSignature>,
    pub images: Vec<(String, OpenedImage)>,
}

impl EditableSignatures {
    pub fn get(&self, address_id: &str) -> Option<&EditableSignature> {
        self.list.iter().find(|s| s.address_id == address_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureDraft {
    pub mode: SignatureMode,
    pub source: String,
    pub body_html: String,
    pub enabled: bool,
    pub append_on_reply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("unsupported image type")]
    BadType,
    #[error("image too large")]
    TooLarge,
    #[error("image too large once encrypted")]
    TooLargeEncrypted,
    #[error("signature {0}")]
    Seal(SignatureError),
    #[error("api {0:?}")]
    Api(ApiError),
}

impl From<SignatureError> for EditError {
    fn from(e: SignatureError) -> Self {
        Self::Seal(e)
    }
}

impl From<ApiError> for EditError {
    fn from(e: ApiError) -> Self {
        Self::Api(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Stored {
        updated_at: String,
        enabled: bool,
        append_on_reply: bool,
        body_html: String,
        images: Vec<(String, OpenedImage)>,
    },
    Removed,
}

pub struct Target<'a> {
    pub account_id: &'a str,
    pub address_id: &'a str,
    pub alias_id: Option<&'a str>,
}

impl Target<'_> {
    fn seal(&self) -> SealTarget<'_> {
        SealTarget {
            account_id: self.account_id,
            alias_id: self.alias_id,
        }
    }
}

fn open_all(
    core: &Arc<Core>,
    account_id: &str,
    records: Vec<SignatureRecord>,
) -> Vec<EditableSignature> {
    records
        .into_iter()
        .map(|r| {
            let opened = match open_signature(core.keystore(), account_id, &r) {
                OpenedSignature::Doc { doc, .. } => Opened::Doc(doc),
                OpenedSignature::Locked => Opened::Locked,
                OpenedSignature::Unreadable => Opened::Unreadable,
            };
            EditableSignature {
                address_id: r.address_id,
                opened,
                enabled: r.enabled,
                append_on_reply: r.append_on_reply,
                updated_at: r.updated_at,
            }
        })
        .collect()
}

pub async fn fetch_image(
    core: &Arc<Core>,
    account_id: &str,
    address_id: &str,
    object_key: &str,
) -> Option<OpenedImage> {
    let ciphertext = signatures::image_content(core.api(), account_id, address_id, object_key)
        .await
        .ok()?;
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        open_signature_image(worker.keystore(), &account, &ciphertext).ok()
    })
    .await
    .ok()
    .flatten()
}

pub async fn load(core: &Arc<Core>, account_id: &str) -> Result<EditableSignatures, ApiError> {
    let records = signatures::list(core.api(), account_id).await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let list = tokio::task::spawn_blocking(move || open_all(&worker, &account, records))
        .await
        .unwrap_or_default();
    let mut wanted: Vec<(String, String)> = Vec::new();
    for sig in &list {
        if let Opened::Doc(doc) = &sig.opened {
            for key in thelemail_render::signature_image_keys(&doc.body_html) {
                if !wanted.iter().any(|(k, _)| *k == key) {
                    wanted.push((key, sig.address_id.clone()));
                }
            }
        }
    }
    let images = stream::iter(wanted)
        .map(|(key, address)| async move {
            fetch_image(core, account_id, &address, &key)
                .await
                .map(|image| (key, image))
        })
        .buffer_unordered(CONCURRENCY)
        .filter_map(|x| async move { x })
        .collect()
        .await;
    Ok(EditableSignatures { list, images })
}

fn extension_for(content_type: &str) -> &'static str {
    match content_type {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    }
}

pub async fn upload_image(
    core: &Arc<Core>,
    target: &Target<'_>,
    bytes: &[u8],
    content_type: &str,
) -> Result<String, EditError> {
    if !ACCEPTED_IMAGE_TYPES.contains(&content_type) {
        return Err(EditError::BadType);
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(EditError::TooLarge);
    }
    let filename = format!("signature.{}", extension_for(content_type));
    let sealed = seal_signature_image(core, target.seal(), bytes, &filename, content_type).await?;
    if sealed.ciphertext.len() > MAX_SEALED_IMAGE_BYTES {
        return Err(EditError::TooLargeEncrypted);
    }
    let size = sealed.ciphertext.len() as u64;
    let grant = signatures::image_upload_url(
        core.api(),
        target.account_id,
        &ImageUploadRequest {
            address_id: target.address_id.to_owned(),
            ciphertext_size_bytes: size,
            ciphertext_sha256: sealed.ciphertext_sha256.clone(),
        },
    )
    .await?;
    core.api()
        .put_blob(
            target.account_id,
            &grant.upload_path,
            &sealed.ciphertext,
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .map_err(|e| match e {
            PutError::Api(err) => err,
            PutError::Cancelled => ApiError::Request,
        })?;
    let committed = signatures::commit_image(
        core.api(),
        target.account_id,
        &CommitImage {
            address_id: target.address_id.to_owned(),
            object_key: grant.object_key,
            ciphertext_size_bytes: size,
            ciphertext_sha256: sealed.ciphertext_sha256,
            key_fingerprint: sealed.key_fingerprint,
        },
    )
    .await?;
    Ok(committed.object_key)
}

pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

fn decode_data_uri(src: &str) -> Option<(Vec<u8>, String)> {
    let rest = src.get(..5).filter(|p| p.eq_ignore_ascii_case("data:"))?;
    let rest = &src[rest.len()..];
    let (meta, payload) = rest.split_once(',')?;
    let (content_type, base64) = match meta.split_once(';') {
        Some((ct, enc)) => (ct, enc.eq_ignore_ascii_case("base64")),
        None => (meta, false),
    };
    if content_type.is_empty() || !base64 {
        return None;
    }
    let bytes = STANDARD.decode(payload.trim()).ok()?;
    Some((bytes, content_type.to_ascii_lowercase()))
}

fn is_remote(src: &str) -> bool {
    let lower = src.get(..8).unwrap_or(src).to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosted {
    pub html: String,
    pub hosted: usize,
    pub failed: usize,
    pub images: Vec<(String, OpenedImage)>,
}

pub async fn host_images(core: &Arc<Core>, target: &Target<'_>, html: &str) -> Hosted {
    let unchanged = |failed| Hosted {
        html: html.to_owned(),
        hosted: 0,
        failed,
        images: Vec::new(),
    };
    let sources = unhosted_image_sources(html);
    if sources.is_empty() {
        return unchanged(0);
    }
    let mut remote: Vec<String> = Vec::new();
    for src in sources.iter().filter(|s| is_remote(s)) {
        if !remote.contains(src) && remote.len() < MAX_REMOTE_FETCH {
            remote.push(src.clone());
        }
    }
    let mut fetched: HashMap<String, (Vec<u8>, String)> = HashMap::new();
    if !remote.is_empty() {
        match fetch_remote_images(core.api(), target.account_id, &remote).await {
            Ok(images) => {
                for image in images {
                    if let Ok(bytes) = STANDARD.decode(&image.data_base64) {
                        fetched.insert(image.url, (bytes, image.content_type.to_ascii_lowercase()));
                    }
                }
            }
            Err(_) => return unchanged(sources.len()),
        }
    }
    let mut unique: Vec<String> = Vec::new();
    for src in &sources {
        if !unique.contains(src) {
            unique.push(src.clone());
        }
    }
    let uploads: Vec<(String, Option<(String, OpenedImage)>)> = stream::iter(unique)
        .map(|src| {
            let source = if is_remote(&src) {
                fetched.get(&src).cloned()
            } else {
                decode_data_uri(&src)
            };
            async move {
                let Some((bytes, content_type)) = source else {
                    return (src, None);
                };
                match upload_image(core, target, &bytes, &content_type).await {
                    Ok(key) => (
                        src,
                        Some((
                            key,
                            OpenedImage {
                                bytes,
                                content_type,
                            },
                        )),
                    ),
                    Err(_) => (src, None),
                }
            }
        })
        .buffer_unordered(CONCURRENCY)
        .collect()
        .await;
    let keys: HashMap<&str, &str> = uploads
        .iter()
        .filter_map(|(src, up)| up.as_ref().map(|(key, _)| (src.as_str(), key.as_str())))
        .collect();
    let hosted = sources
        .iter()
        .filter(|s| keys.contains_key(s.as_str()))
        .count();
    let html = host_signature_images(html, |src| keys.get(src).map(|k| (*k).to_owned()));
    let images = uploads.into_iter().filter_map(|(_, up)| up).collect();
    Hosted {
        html,
        hosted,
        failed: sources.len() - hosted,
        images,
    }
}

pub fn collect_images(html: &str) -> Vec<SignatureDocImage> {
    thelemail_render::signature_image_keys(html)
        .into_iter()
        .map(|object_key| SignatureDocImage {
            object_key,
            content_type: IMAGE_LIST_TYPE.to_owned(),
        })
        .collect()
}

pub async fn save(
    core: &Arc<Core>,
    target: &Target<'_>,
    draft: &SignatureDraft,
    exists: bool,
) -> Result<Saved, EditError> {
    let hosted = host_images(core, target, &draft.body_html).await;
    let body_html = hosted.html;
    let images = hosted.images;
    if !has_renderable_html(&body_html) && exists {
        signatures::delete(core.api(), target.account_id, target.address_id).await?;
        return Ok(Saved::Removed);
    }
    let doc = SignatureDoc {
        v: 1,
        mode: draft.mode,
        source: draft.source.clone(),
        images: collect_images(&body_html),
        body_html: body_html.clone(),
    };
    let input = seal_signature(
        core,
        target.seal(),
        &doc,
        draft.enabled,
        draft.append_on_reply,
    )
    .await?;
    let record =
        signatures::upsert(core.api(), target.account_id, target.address_id, &input).await?;
    Ok(Saved::Stored {
        updated_at: record.updated_at,
        enabled: record.enabled,
        append_on_reply: record.append_on_reply,
        body_html,
        images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_uris_decode_only_as_base64_images() {
        assert_eq!(
            decode_data_uri("data:image/PNG;base64,AAEC"),
            Some((vec![0, 1, 2], "image/png".to_owned()))
        );
        assert_eq!(decode_data_uri("data:image/png,raw"), None);
        assert_eq!(decode_data_uri("data:;base64,AA"), None);
        assert_eq!(decode_data_uri("https://x.test/i.png"), None);
    }

    #[test]
    fn image_type_reads_the_magic_bytes() {
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(image_type(b"GIF89a.."), Some("image/gif"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"<svg xmlns"), None);
    }

    #[test]
    fn image_list_has_unique_keys() {
        let html = "<p><img data-thelemail-sig-image=\"a\" src=\"\"><img data-thelemail-sig-image=\"a\" src=\"\"><img data-thelemail-sig-image=\"b\" src=\"\"></p>";
        let keys: Vec<_> = collect_images(html)
            .into_iter()
            .map(|i| i.object_key)
            .collect();
        assert_eq!(keys, vec!["a", "b"]);
    }
}
