use std::collections::HashMap;
use std::sync::Arc;

use super::error::SendError;
use super::keys::{KeyMaterial, armored_fingerprint, signer_hex, unreachable};
use crate::Core;
use crate::directory::codes::DirectoryCode;
use crate::directory::tlog::{Access, SEND_LOG_AGE};
use crate::directory::{self, Outcome, VerifiedReadDelegate};
use crate::recipient::canonical;
use crate::trust::RecipientBlock;

pub type AcceptedKeys = HashMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRecipient {
    pub account_id: String,
    pub key: KeyMaterial,
    pub full_name: String,
    pub read_delegates: Vec<VerifiedReadDelegate>,
}

pub async fn resolve_recipient(
    core: &Arc<Core>,
    account_id: &str,
    email: &str,
    accepted: &AcceptedKeys,
) -> Result<ResolvedRecipient, SendError> {
    let normalised = canonical(email);
    let accept = accepted.get(&normalised).map(String::as_str);
    let _ = core
        .log()
        .sync(Access::of(core, account_id), SEND_LOG_AGE)
        .await;
    match directory::recipient(core, account_id, &normalised, accept).await {
        Outcome::Verified(found) => {
            let armored = found
                .verification
                .pq_public_key_armored
                .unwrap_or(found.verification.public_key_armored);
            let fingerprint_b64 =
                armored_fingerprint(&armored).ok_or(SendError::RecipientKeyInvalid)?;
            Ok(ResolvedRecipient {
                account_id: found.verification.statement.account_id,
                key: KeyMaterial {
                    public_key_armored: armored,
                    fingerprint_b64,
                },
                full_name: found.full_name,
                read_delegates: found.read_delegates,
            })
        }
        Outcome::Refused(refusal) => {
            let block = Box::new(RecipientBlock::refused(
                &refusal,
                &normalised,
                &signer_hex(),
            ));
            if refusal.code == DirectoryCode::FingerprintChanged {
                Err(SendError::Tofu(block))
            } else {
                Err(SendError::DirectoryVerificationFailed {
                    address: email.to_owned(),
                    inner: Some(refusal.code),
                    block,
                })
            }
        }
        Outcome::NotFound => Err(SendError::RecipientUnknown {
            address: email.to_owned(),
        }),
        Outcome::Unreachable(u) => Err(unreachable(u, &normalised)),
    }
}
