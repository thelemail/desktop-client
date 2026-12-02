use std::sync::Arc;

use thelemail_keystore::attframe;
use thelemail_mime::Disposition;
use tokio_util::sync::CancellationToken;

use super::doc::{DraftAttachmentMeta, DraftError};
use crate::Core;
use crate::api::Call;
use crate::api::drafts::{self as api, BundleUploadRequest};
use crate::api::messages::BlobPointer;
use crate::compose::upload::{Source, frame};
use crate::send::SendError;
use crate::send::keys::{encrypt_to, sender_key, sha256_b64};

const FALLBACK_NAME: &str = "attachment";
const FALLBACK_TYPE: &str = "application/octet-stream";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub plaintext: Vec<u8>,
    pub metas: Vec<DraftAttachmentMeta>,
}

fn disposition_name(d: Disposition) -> &'static str {
    match d {
        Disposition::Attachment => "attachment",
        Disposition::Inline => "inline",
    }
}

pub fn pack(sources: &[Source]) -> Result<Packed, DraftError> {
    let mut plaintext = Vec::new();
    let mut metas = Vec::with_capacity(sources.len());
    for source in sources {
        let named = Source {
            filename: if source.filename.is_empty() {
                FALLBACK_NAME.to_owned()
            } else {
                source.filename.clone()
            },
            content_type: if source.content_type.is_empty() {
                FALLBACK_TYPE.to_owned()
            } else {
                source.content_type.clone()
            },
            ..source.clone()
        };
        let framed = frame(&named).map_err(DraftError::Send)?;
        metas.push(DraftAttachmentMeta {
            filename: named.filename,
            mime: named.content_type,
            size: source.bytes.len() as u64,
            disposition: disposition_name(source.disposition).to_owned(),
            content_id: source.content_id.clone(),
            offset: plaintext.len() as u64,
            length: framed.len() as u64,
        });
        plaintext.extend_from_slice(&framed);
    }
    Ok(Packed { plaintext, metas })
}

pub fn unpack(plaintext: &[u8], metas: &[DraftAttachmentMeta]) -> Result<Vec<Source>, DraftError> {
    metas
        .iter()
        .map(|meta| {
            let start = usize::try_from(meta.offset).map_err(|_| DraftError::Bundle)?;
            let len = usize::try_from(meta.length).map_err(|_| DraftError::Bundle)?;
            let end = start.checked_add(len).ok_or(DraftError::Bundle)?;
            let slice = plaintext.get(start..end).ok_or(DraftError::Bundle)?;
            let (header, payload) = attframe::parse(slice).map_err(|_| DraftError::Bundle)?;
            let pick = |a: String, b: &str, c: &str| {
                if !a.is_empty() {
                    a
                } else if !b.is_empty() {
                    b.to_owned()
                } else {
                    c.to_owned()
                }
            };
            Ok(Source {
                filename: pick(header.filename, &meta.filename, FALLBACK_NAME),
                content_type: pick(header.content_type, &meta.mime, FALLBACK_TYPE),
                disposition: if header.disposition == "inline" {
                    Disposition::Inline
                } else {
                    Disposition::Attachment
                },
                content_id: header.content_id,
                bytes: Arc::new(payload),
            })
        })
        .collect()
}

pub async fn upload(
    core: &Arc<Core>,
    account_id: &str,
    draft_id: &str,
    sources: &[Source],
) -> Result<(String, Vec<DraftAttachmentMeta>), DraftError> {
    let key = sender_key(core, account_id, None).await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let sources = sources.to_vec();
    let armored = key.public_key_armored.clone();
    let (cipher, metas) = tokio::task::spawn_blocking(move || {
        let packed = pack(&sources)?;
        let cipher = encrypt_to(worker.keystore(), &account, &packed.plaintext, &armored)?;
        Ok::<_, DraftError>((cipher, packed.metas))
    })
    .await
    .map_err(|_| DraftError::Send(SendError::Locked { alias: false }))??;
    let grant = api::bundle_upload(
        core.api(),
        account_id,
        draft_id,
        &BundleUploadRequest {
            ciphertext_size_bytes: cipher.len() as u64,
            ciphertext_sha256: sha256_b64(&cipher),
            key_fingerprint: key.fingerprint_b64.clone(),
        },
    )
    .await?;
    core.api()
        .put_blob(
            account_id,
            &grant.put_path,
            &cipher,
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .map_err(|err| match err {
            crate::api::PutError::Api(err) => DraftError::Api(err),
            crate::api::PutError::Cancelled => DraftError::Bundle,
        })?;
    Ok((grant.upload_id, metas))
}

pub async fn restore(
    core: &Arc<Core>,
    account_id: &str,
    pointer: &BlobPointer,
    metas: &[DraftAttachmentMeta],
) -> Result<Vec<Source>, DraftError> {
    let url = core
        .net()
        .config()
        .api_base
        .join(&pointer.path)
        .map_err(|_| DraftError::Document)?;
    let resp = core
        .api()
        .send(account_id, Call::blob(url.to_string()))
        .await?;
    if pointer
        .sha256
        .as_ref()
        .is_some_and(|want| *want != sha256_b64(&resp.body))
    {
        return Err(DraftError::Decrypt("invalid_ciphertext"));
    }
    let worker = core.clone();
    let account = account_id.to_owned();
    let metas = metas.to_vec();
    tokio::task::spawn_blocking(move || {
        let plain = worker
            .keystore()
            .decrypt_bytes(&account, &resp.body, None)
            .map_err(DraftError::Decrypt)?;
        unpack(&plain, &metas)
    })
    .await
    .map_err(|_| DraftError::Decrypt("locked"))?
}

#[cfg(test)]
mod tests;
