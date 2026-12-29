use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use thelemail_keystore::{EncryptArgs, EncryptResponse, GetPublicKeyResponse};

use crate::Core;
use crate::api::ApiError;
use crate::api::blocked_senders::{self, BlockedSender};
use crate::collections::rules::js_trim;
use crate::keystore::{OwnKeyBlock, confirm_own_key};

use super::row::MailRow;
use super::{MailFolder, SystemFolder};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BlockError {
    #[error("locked")]
    Locked,
    #[error("own key unconfirmed")]
    Unconfirmed(OwnKeyBlock),
    #[error("seal failed")]
    SealFailed,
    #[error("request failed")]
    Api(ApiError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedEntry {
    pub id: String,
    pub created_at: String,
    pub address: Option<String>,
}

pub fn normalize_address(address: &str) -> String {
    js_trim(address).to_lowercase()
}

pub fn is_full_address(address: &str) -> bool {
    if address.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = address.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    domain
        .rfind('.')
        .is_some_and(|dot| dot > 0 && dot + 1 < domain.len())
}

fn in_bin(folder: &MailFolder) -> bool {
    folder.is(SystemFolder::Spam) || folder.is(SystemFolder::Trash)
}

pub fn blockable_from(core: &Core, account_id: &str, address: &str) -> Vec<MailRow> {
    core.mailbox()
        .messages_from(account_id, address)
        .into_iter()
        .filter(|row| !in_bin(&row.folder))
        .collect()
}

async fn seal_address(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<String, BlockError> {
    confirm_own_key(core, account_id)
        .await
        .map_err(BlockError::Unconfirmed)?;
    let worker = core.clone();
    let account = account_id.to_owned();
    let plaintext = address.as_bytes().to_vec();
    tokio::task::spawn_blocking(move || {
        let ks = worker.keystore();
        let GetPublicKeyResponse::Ok {
            public_key_armored, ..
        } = ks.get_internal_public_key(&account)
        else {
            return Err(BlockError::Locked);
        };
        match ks.encrypt(EncryptArgs {
            account_id: account,
            recipient_public_key_armored: public_key_armored,
            plaintext,
            sign_with_vault_key: true,
            alias_id: None,
        }) {
            EncryptResponse::Ok { ciphertext, .. } => Ok(STANDARD.encode(ciphertext)),
            EncryptResponse::Err { code: "locked", .. } => Err(BlockError::Locked),
            EncryptResponse::Err { .. } => Err(BlockError::SealFailed),
        }
    })
    .await
    .map_err(|_| BlockError::SealFailed)?
}

pub async fn block_sender(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<BlockedSender, BlockError> {
    let normalized = normalize_address(address);
    let sealed = seal_address(core, account_id, &normalized).await?;
    blocked_senders::add(core.api(), account_id, &normalized, Some(&sealed))
        .await
        .map_err(BlockError::Api)
}

fn unseal_address(core: &Core, account_id: &str, sealed: &str) -> Option<String> {
    let ciphertext = STANDARD.decode(sealed).ok()?;
    let plain = core
        .keystore()
        .decrypt_bytes(account_id, &ciphertext, None)
        .ok()?;
    let text = String::from_utf8(plain).ok()?;
    let address = js_trim(&text);
    (!address.is_empty()).then(|| address.to_owned())
}

pub async fn blocked(core: &Arc<Core>, account_id: &str) -> Result<Vec<BlockedEntry>, ApiError> {
    let senders = blocked_senders::list(core.api(), account_id).await?;
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        senders
            .into_iter()
            .map(|s| BlockedEntry {
                address: s
                    .sealed_label
                    .as_deref()
                    .and_then(|sealed| unseal_address(&worker, &account, sealed)),
                id: s.id,
                created_at: s.created_at,
            })
            .collect()
    })
    .await
    .map_err(|e| ApiError::Decode(e.to_string()))
}

pub async fn reindex_blocked(core: Arc<Core>, account_id: String) {
    let senders = match blocked_senders::list(core.api(), &account_id).await {
        Ok(senders) => senders,
        Err(err) => {
            tracing::debug!("blocked senders: list failed: {err}");
            return;
        }
    };
    for sender in senders.into_iter().filter(|s| s.needs_reindex) {
        let Some(sealed) = sender.sealed_label else {
            continue;
        };
        let (worker, account) = (core.clone(), account_id.clone());
        let opened =
            tokio::task::spawn_blocking(move || unseal_address(&worker, &account, &sealed)).await;
        let Ok(Some(address)) = opened else {
            continue;
        };
        if let Err(err) =
            blocked_senders::reindex(core.api(), &account_id, &sender.id, &address).await
        {
            tracing::debug!("blocked senders: reindex failed: {err}");
        }
    }
}

pub async fn unblock(core: &Arc<Core>, account_id: &str, id: &str) -> Result<(), ApiError> {
    blocked_senders::remove(core.api(), account_id, id).await
}

#[cfg(test)]
mod tests;
