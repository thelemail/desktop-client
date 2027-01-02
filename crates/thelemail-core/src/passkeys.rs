use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thelemail_keystore::PasskeyIdentity;
use thelemail_webauthn::{Anchor, Asserted, Error, Registered, Secret, SecretInput};
use zeroize::Zeroizing;

use crate::Core;
use crate::api::passkeys::{self as api, Answer, Passkeys};
use crate::api::twofactor::EnrollAction;
use crate::api::{ApiError, session::Rotated};
use crate::signin::StepUpError;

pub trait Authenticator: Send + Sync {
    fn create<'a>(
        &'a self,
        options: &'a Value,
        input: SecretInput,
    ) -> BoxFuture<'a, Result<Registered, Error>>;

    fn get<'a>(
        &'a self,
        options: &'a Value,
        input: Option<SecretInput>,
    ) -> BoxFuture<'a, Result<Asserted, Error>>;
}

impl Authenticator for Anchor {
    fn create<'a>(
        &'a self,
        options: &'a Value,
        input: SecretInput,
    ) -> BoxFuture<'a, Result<Registered, Error>> {
        Box::pin(thelemail_webauthn::create_unlock(options, input, *self))
    }

    fn get<'a>(
        &'a self,
        options: &'a Value,
        input: Option<SecretInput>,
    ) -> BoxFuture<'a, Result<Asserted, Error>> {
        Box::pin(thelemail_webauthn::get_unlock(options, input, *self))
    }
}

pub(crate) fn credential_id(passkey: &PasskeyIdentity) -> Option<String> {
    passkey.credential_id().map(|id| URL_SAFE_NO_PAD.encode(id))
}

pub(crate) async fn evaluate(
    authenticator: &dyn Authenticator,
    passkey: &PasskeyIdentity,
) -> Result<Option<Secret>, Error> {
    let (Some(id), Some(input)) = (credential_id(passkey), passkey.input()) else {
        return Ok(None);
    };
    let challenge: [u8; 32] = rand::random();
    let options = json!({
        "challenge": URL_SAFE_NO_PAD.encode(challenge),
        "rpId": passkey.rp_id,
        "allowCredentials": [{"type": "public-key", "id": id}],
        "userVerification": "required",
    });
    let asserted = authenticator.get(&options, Some(input)).await?;
    Ok(asserted.secret)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    account_id: String,
    credential_id: String,
    prf_input: String,
}

pub struct Known {
    path: PathBuf,
    entries: Mutex<Vec<Entry>>,
}

impl Known {
    pub(crate) fn load(path: PathBuf) -> Self {
        let entries = std::fs::read(&path)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    pub(crate) fn latest(&self, account_id: Option<&str>) -> Option<SecretInput> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|e| account_id.is_none_or(|id| e.account_id == id))
            .find_map(|e| URL_SAFE_NO_PAD.decode(&e.prf_input).ok()?.try_into().ok())
    }

    pub(crate) fn remember(&self, account_id: &str, passkey: &PasskeyIdentity) {
        let (Some(credential_id), Some(input)) = (credential_id(passkey), passkey.input()) else {
            return;
        };
        self.update(|entries| {
            entries.retain(|e| e.credential_id != credential_id);
            entries.insert(
                0,
                Entry {
                    account_id: account_id.to_owned(),
                    credential_id,
                    prf_input: URL_SAFE_NO_PAD.encode(input),
                },
            );
        });
    }

    pub(crate) fn drop_credential(&self, credential_id: &str) {
        self.update(|entries| entries.retain(|e| e.credential_id != credential_id));
    }

    pub(crate) fn forget(&self, account_id: &str) {
        self.update(|entries| entries.retain(|e| e.account_id != account_id));
    }

    fn update(&self, change: impl FnOnce(&mut Vec<Entry>)) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let before = entries.clone();
        change(&mut entries);
        if *entries != before
            && let Err(err) = write(&self.path, &entries)
        {
            tracing::warn!("passkeys: the local list was not saved: {err}");
        }
    }
}

fn write(path: &Path, entries: &[Entry]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let staged = path.with_extension("json.tmp");
    std::fs::write(&staged, serde_json::to_vec(entries)?)?;
    std::fs::rename(&staged, path)
}

pub fn supported() -> bool {
    thelemail_webauthn::unlock_supported()
}

pub async fn list(core: &Core, account_id: &str) -> Result<Passkeys, ApiError> {
    api::list(core.api(), account_id).await
}

pub async fn offered(core: &Core) -> bool {
    supported() && api::available(core.api()).await.unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasskeyStepUpError {
    #[error(transparent)]
    Prompt(#[from] Error),
    #[error(transparent)]
    Refused(#[from] StepUpError),
}

impl From<ApiError> for PasskeyStepUpError {
    fn from(err: ApiError) -> Self {
        Self::Refused(StepUpError::from_api(&err, true))
    }
}

async fn answer(
    core: &Core,
    account_id: &str,
    authenticator: &dyn Authenticator,
) -> Result<Answer, PasskeyStepUpError> {
    let challenge = api::step_up_init(core.api(), account_id).await?;
    let asserted = authenticator.get(&challenge.public_key, None).await?;
    Ok(Answer {
        challenge_id: challenge.challenge_id,
        credential: asserted.credential,
    })
}

pub async fn step_up(
    core: &Arc<Core>,
    account_id: &str,
    authenticator: &dyn Authenticator,
) -> Result<(), PasskeyStepUpError> {
    let answer = answer(core, account_id, authenticator).await?;
    let rotated: Rotated = api::step_up_confirm(core.api(), account_id, &answer).await?;
    if rotated.account_id != account_id {
        return Err(StepUpError::Network.into());
    }
    core.auth().adopt_typed(
        account_id,
        &rotated.access_token,
        rotated.token_type,
        Duration::from_secs(rotated.expires_in_seconds),
        rotated.csrf_token.as_deref(),
    );
    Ok(())
}

pub async fn enroll_grant(
    core: &Arc<Core>,
    account_id: &str,
    authenticator: &dyn Authenticator,
    action: EnrollAction,
) -> Result<Zeroizing<String>, PasskeyStepUpError> {
    let answer = answer(core, account_id, authenticator).await?;
    let grant = api::enroll_confirm(core.api(), account_id, action, &answer).await?;
    Ok(Zeroizing::new(grant.grant.clone()))
}

#[cfg(test)]
pub(crate) mod tests;
