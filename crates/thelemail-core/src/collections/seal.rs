use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use thelemail_keystore::{
    AuthScheme, EncryptArgs, EncryptResponse, GetPublicKeyResponse, Keystore,
};

use super::rules::js_trim;
use crate::Core;
use crate::directory::{self, Outcome};

pub const META_SCHEMA_VERSION: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub color: Option<String>,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedMeta {
    pub sealed_meta: String,
    pub fingerprint: String,
    pub schema_version: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnKeyBlock {
    Unverified,
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("locked")]
    Locked,
    #[error("failed")]
    Failed,
    #[error("own key unconfirmed")]
    Unconfirmed(OwnKeyBlock),
}

#[derive(Serialize)]
struct Plain<'a> {
    n: &'a str,
    c: Option<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    f: bool,
}

pub fn encode_meta(meta: &Meta) -> Vec<u8> {
    serde_json::to_vec(&Plain {
        n: &meta.name,
        c: meta.color.as_deref(),
        f: meta.favorite,
    })
    .expect("meta json")
}

pub fn parse_meta(plain: &[u8]) -> Option<Meta> {
    let value: serde_json::Value = serde_json::from_str(&String::from_utf8_lossy(plain)).ok()?;
    let object = value.as_object()?;
    let name = object.get("n")?.as_str()?;
    if js_trim(name).is_empty() {
        return None;
    }
    Some(Meta {
        name: name.to_owned(),
        color: object.get("c").and_then(|c| c.as_str()).map(str::to_owned),
        favorite: object.get("f").and_then(|f| f.as_bool()) == Some(true),
    })
}

pub fn open_meta(ks: &Keystore, account_id: &str, sealed_meta: &str) -> Option<Meta> {
    let bytes = STANDARD.decode(sealed_meta).ok()?;
    let plain = ks.decrypt_bytes(account_id, &bytes, None).ok()?;
    parse_meta(&plain)
}

pub fn seal_with(ks: &Keystore, account_id: &str, meta: &Meta) -> Result<SealedMeta, SealError> {
    let GetPublicKeyResponse::Ok {
        public_key_armored,
        fingerprint,
        ..
    } = ks.get_public_key(account_id)
    else {
        return Err(SealError::Locked);
    };
    match ks.encrypt(EncryptArgs {
        account_id: account_id.to_owned(),
        recipient_public_key_armored: public_key_armored,
        plaintext: encode_meta(meta),
        sign_with_vault_key: true,
        alias_id: None,
    }) {
        EncryptResponse::Ok { ciphertext, .. } => Ok(SealedMeta {
            sealed_meta: STANDARD.encode(ciphertext),
            fingerprint: STANDARD.encode(fingerprint),
            schema_version: META_SCHEMA_VERSION,
        }),
        EncryptResponse::Err { code: "locked", .. } => Err(SealError::Locked),
        EncryptResponse::Err { .. } => Err(SealError::Failed),
    }
}

async fn confirm_own_key(core: &Arc<Core>, account_id: &str) -> Result<(), OwnKeyBlock> {
    let Some(email) = crate::keystore::status(core)
        .accounts
        .into_iter()
        .find(|a| a.account_id == account_id && a.unlocked && a.auth_scheme == AuthScheme::OpaqueV1)
        .map(|a| a.email)
    else {
        return Ok(());
    };
    let GetPublicKeyResponse::Ok { fingerprint, .. } = core.keystore().get_public_key(account_id)
    else {
        return Ok(());
    };
    match directory::own(core, account_id, &email, &hex::encode(fingerprint)).await {
        Outcome::Verified(_) => Ok(()),
        Outcome::Refused(_) => Err(OwnKeyBlock::Unverified),
        Outcome::NotFound | Outcome::Unreachable(_) => Err(OwnKeyBlock::Unreachable),
    }
}

pub async fn seal_meta(
    core: &Arc<Core>,
    account_id: &str,
    meta: Meta,
) -> Result<SealedMeta, SealError> {
    confirm_own_key(core, account_id)
        .await
        .map_err(SealError::Unconfirmed)?;
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || seal_with(worker.keystore(), &account, &meta))
        .await
        .map_err(|_| SealError::Failed)?
}

#[cfg(test)]
mod tests;
