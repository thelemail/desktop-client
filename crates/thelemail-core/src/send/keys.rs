use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};
use thelemail_keystore::{
    AliasKeyGrantInput, EncryptArgs, EncryptResponse, GetPublicKeyResponse, Keystore,
    LoadAliasKeysArgs, LoadAliasKeysResponse,
};

use super::error::{EncryptStage, SendError};
use crate::Core;
use crate::api::aliases::{self, AliasKeyGrant};
use crate::api::send::{AttachmentDescriptor, SendEnvelope};
use crate::directory::codes::DirectoryCode;
use crate::directory::{self, Unreachable};
use crate::keystore::{OwnKeyBlock, confirm_own_key};
use crate::trust::RecipientBlock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyMaterial {
    pub public_key_armored: String,
    pub fingerprint_b64: String,
}

pub fn armored_fingerprint(armored: &str) -> Option<String> {
    let info = thelemail_trust::verify::inspect(armored).ok()?;
    hex::decode(info.fingerprint.to_lowercase())
        .ok()
        .map(|bytes| STANDARD.encode(bytes))
}

pub(crate) fn signer_hex() -> String {
    directory::roots::directory_root()
        .map(|r| r.fingerprint.clone())
        .unwrap_or_default()
}

pub(crate) fn unreachable(u: Unreachable, requested: &str) -> SendError {
    match u {
        Unreachable::Api(err) => SendError::from_api(&err),
        Unreachable::Locked => SendError::Locked { alias: false },
        Unreachable::Log(DirectoryCode::TlogClockBehind) => SendError::ClockBehind,
        Unreachable::Log(_) => SendError::NewestKeyUnconfirmed {
            address: requested.to_owned(),
        },
        Unreachable::Store | Unreachable::Verifier => SendError::DirectoryVerificationFailed {
            address: requested.to_owned(),
            inner: None,
            block: Box::new(RecipientBlock::unverified(requested, &signer_hex())),
        },
    }
}

pub async fn sender_key(
    core: &Arc<Core>,
    account_id: &str,
    alias_id: Option<&str>,
) -> Result<KeyMaterial, SendError> {
    confirm_own_key(core, account_id)
        .await
        .map_err(|block| match block {
            OwnKeyBlock::Unverified => SendError::AccountKeyUnverified,
            OwnKeyBlock::Unreachable => SendError::AccountKeyUnchecked,
        })?;
    let Some(alias_id) = alias_id else {
        let GetPublicKeyResponse::Ok {
            public_key_armored,
            fingerprint,
            ..
        } = core.keystore().get_internal_public_key(account_id)
        else {
            return Err(SendError::Locked { alias: false });
        };
        return Ok(KeyMaterial {
            public_key_armored,
            fingerprint_b64: STANDARD.encode(fingerprint),
        });
    };
    let grants = load_alias_keys(core, account_id).await?;
    let Some(loaded) = core.keystore().alias_fingerprint(account_id, alias_id) else {
        return Err(SendError::Locked { alias: true });
    };
    let loaded = loaded.to_lowercase();
    let grant = grants
        .into_iter()
        .find(|g| {
            g.alias_id == alias_id
                && STANDARD
                    .decode(&g.alias_key_fingerprint)
                    .is_ok_and(|fp| hex::encode(fp) == loaded)
        })
        .ok_or(SendError::AliasKeyStale)?;
    let served =
        armored_fingerprint(&grant.alias_public_key_armored).ok_or(SendError::AliasKeyStale)?;
    if served != grant.alias_key_fingerprint {
        return Err(SendError::AliasKeyStale);
    }
    Ok(KeyMaterial {
        public_key_armored: grant.alias_public_key_armored,
        fingerprint_b64: served,
    })
}

pub async fn load_alias_keys(
    core: &Arc<Core>,
    account_id: &str,
) -> Result<Vec<AliasKeyGrant>, SendError> {
    let grants = aliases::list_keys(core.api(), account_id)
        .await
        .map_err(|e| SendError::from_api(&e))?;
    if grants.is_empty() {
        return Ok(grants);
    }
    let args = LoadAliasKeysArgs {
        account_id: account_id.to_owned(),
        grants: grants
            .iter()
            .filter_map(|g| {
                Some(AliasKeyGrantInput {
                    alias_id: g.alias_id.clone(),
                    key_version: g.key_version,
                    alias_key_fingerprint_hex: hex::encode(
                        STANDARD.decode(&g.alias_key_fingerprint).ok()?,
                    ),
                    wrapped_private_key_armored: String::from_utf8(
                        STANDARD.decode(&g.wrapped_private_key).ok()?,
                    )
                    .ok()?,
                    member_key_fingerprint_hex: None,
                })
            })
            .collect(),
    };
    let worker = core.clone();
    let loaded = tokio::task::spawn_blocking(move || worker.keystore().load_alias_keys(args))
        .await
        .map_err(|_| SendError::Locked { alias: true })?;
    match loaded {
        LoadAliasKeysResponse::Ok { .. } => Ok(grants),
        LoadAliasKeysResponse::Err { .. } => Err(SendError::Locked { alias: true }),
    }
}

pub fn sha256_b64(bytes: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(bytes))
}

pub fn encrypt_to(
    ks: &Keystore,
    account_id: &str,
    plaintext: &[u8],
    recipient_armored: &str,
) -> Result<Vec<u8>, SendError> {
    match ks.encrypt(EncryptArgs {
        account_id: account_id.to_owned(),
        recipient_public_key_armored: recipient_armored.to_owned(),
        plaintext: plaintext.to_vec(),
        sign_with_vault_key: true,
        alias_id: None,
    }) {
        EncryptResponse::Ok { ciphertext, .. } => Ok(ciphertext),
        EncryptResponse::Err { code: "locked", .. } => Err(SendError::Locked { alias: false }),
        EncryptResponse::Err { .. } => Err(SendError::Encrypt(EncryptStage::Keystore)),
    }
}

pub fn build_envelope(
    ks: &Keystore,
    account_id: &str,
    preview: &[u8],
    body: &[u8],
    key: &KeyMaterial,
    attachments: Vec<AttachmentDescriptor>,
) -> Result<SendEnvelope, SendError> {
    let preview_cipher = encrypt_to(ks, account_id, preview, &key.public_key_armored)?;
    let body_cipher = encrypt_to(ks, account_id, body, &key.public_key_armored)?;
    Ok(SendEnvelope {
        encrypted_preview: STANDARD.encode(&preview_cipher),
        preview_key_fingerprint: key.fingerprint_b64.clone(),
        body_sha256: sha256_b64(&body_cipher),
        body_size_bytes: body_cipher.len() as u64,
        encrypted_body: STANDARD.encode(&body_cipher),
        body_key_fingerprint: key.fingerprint_b64.clone(),
        attachments,
    })
}
