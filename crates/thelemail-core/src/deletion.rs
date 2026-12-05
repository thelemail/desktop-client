use std::sync::Arc;

use zeroize::Zeroizing;

use crate::Core;
use crate::api::deletion::{self, Scheduled};
use crate::api::twofactor::Proof;
use crate::api::{ApiError, ErrorCode};
use crate::signin::{Reauth, opaque_reauth};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DeletionError {
    #[error("sign-in upgrade needed")]
    Upgrade,
    #[error("wrong password")]
    Password,
    #[error("code not verified")]
    NotVerified,
    #[error("deletion already scheduled")]
    AlreadyScheduled,
    #[error("workspace has other members")]
    TransferRequired,
    #[error("rate limited")]
    RateLimited,
    #[error("network")]
    Network,
}

impl DeletionError {
    fn from_api(err: &ApiError, with_code: bool) -> Self {
        match err {
            ApiError::Conflict(_) if err.code() == Some(&ErrorCode::WorkspaceTransferRequired) => {
                Self::TransferRequired
            }
            ApiError::Conflict(_) => Self::AlreadyScheduled,
            ApiError::Unauthorized(_) if with_code => Self::NotVerified,
            ApiError::Unauthorized(_) => Self::Password,
            ApiError::RateLimited { .. } => Self::RateLimited,
            _ => Self::Network,
        }
    }
}

pub async fn request(
    core: &Arc<Core>,
    account_id: &str,
    password: &Zeroizing<String>,
    proof: Option<Proof>,
) -> Result<Scheduled, DeletionError> {
    let with_code = proof.is_some();
    opaque_reauth(
        core,
        account_id,
        password,
        |ke1| async move {
            let challenge = deletion::opaque_init(core.api(), account_id, &ke1).await?;
            Ok((challenge.challenge_id, challenge.ke2))
        },
        |challenge_id, ke3| async move {
            deletion::opaque_confirm(core.api(), account_id, &challenge_id, &ke3, proof.as_ref())
                .await
        },
    )
    .await
    .map_err(|failure| match failure {
        Reauth::Upgrade => DeletionError::Upgrade,
        Reauth::Keystore => DeletionError::Network,
        Reauth::Password => DeletionError::Password,
        Reauth::Init(err) => DeletionError::from_api(&err, false),
        Reauth::Confirm(err) => DeletionError::from_api(&err, with_code),
    })
}

#[cfg(test)]
mod tests;
