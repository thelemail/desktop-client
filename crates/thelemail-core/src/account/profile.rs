use std::sync::Arc;

use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::api::me::{self, AvatarUploadRequest, Me, UpdateMe};
use crate::api::{ApiError, PutError};
use crate::avatars::{UploadError, upload_photo};
use crate::{Core, CoreEvent};

const AVATAR_CONTENT_TYPE: &str = "image/jpeg";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AvatarError {
    TooLarge,
    Unsupported,
    Api(ApiError),
}

impl From<ApiError> for AvatarError {
    fn from(err: ApiError) -> Self {
        Self::Api(err)
    }
}

fn store(core: &Arc<Core>, account_id: &str, me: Me) {
    let stored = core
        .account()
        .profiles
        .update(account_id, |current| *current = me.clone());
    if !stored {
        core.account().profiles.seed(account_id, me);
    }
    core.emit(CoreEvent::ProfileChanged {
        account_id: account_id.to_owned(),
    });
}

pub async fn update_profile(
    core: &Arc<Core>,
    account_id: &str,
    input: UpdateMe,
) -> Result<(), ApiError> {
    if input.is_empty() {
        return Ok(());
    }
    let me = me::update(core.api(), account_id, &input).await?;
    store(core, account_id, me);
    Ok(())
}

pub async fn set_avatar(
    core: &Arc<Core>,
    account_id: &str,
    bytes: Vec<u8>,
) -> Result<(), AvatarError> {
    let jpeg = tokio::task::spawn_blocking(move || upload_photo(&bytes))
        .await
        .map_err(|_| AvatarError::Unsupported)?
        .map_err(|e| match e {
            UploadError::TooLarge => AvatarError::TooLarge,
            UploadError::Unsupported => AvatarError::Unsupported,
        })?;
    let request = AvatarUploadRequest {
        size_bytes: jpeg.len() as u64,
        sha256: base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&jpeg)),
        content_type: AVATAR_CONTENT_TYPE.to_owned(),
    };
    let grant = me::avatar_upload_url(core.api(), account_id, &request).await?;
    core.api()
        .put_blob(
            account_id,
            &grant.upload_path,
            &jpeg,
            &|_| {},
            &CancellationToken::new(),
        )
        .await
        .map_err(|e| match e {
            PutError::Api(err) => err,
            PutError::Cancelled => ApiError::Request,
        })?;
    let me = me::commit_avatar(core.api(), account_id, &grant.object_key).await?;
    store(core, account_id, me);
    Ok(())
}

pub async fn remove_avatar(core: &Arc<Core>, account_id: &str) -> Result<(), ApiError> {
    let me = me::delete_avatar(core.api(), account_id).await?;
    store(core, account_id, me);
    Ok(())
}
