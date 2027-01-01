use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use thelemail_keystore::{PasskeyIdentity, PasskeyUnlockArgs, StagedPasskey};
use thelemail_webauthn::{Error, Secret};
use tokio::sync::watch;
use zeroize::Zeroizing;

use super::{Claim, Failure, Ready, SignInError, SignedIn, enter};
use crate::Core;
use crate::api::passkeys::{self as api, Answer, PasskeyGrant};
use crate::api::{ApiError, session};
use crate::passkeys::{self, Authenticator};
use crate::session::{held_cookie, swap_cookie};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasskeySignInError {
    #[error(transparent)]
    Prompt(#[from] Error),
    #[error(transparent)]
    SignIn(#[from] SignInError),
}

impl From<ApiError> for PasskeySignInError {
    fn from(err: ApiError) -> Self {
        Self::SignIn(SignInError::from_api(&err))
    }
}

pub struct PasskeyRequest<'a> {
    pub email: Option<&'a str>,
    pub expect: Option<&'a str>,
    pub remember: bool,
}

#[derive(Debug)]
pub enum PasskeyOutcome {
    SignedIn(SignedIn),
    Again(Box<PendingPasskey>),
}

struct Session {
    core: Arc<Core>,
    claim: Claim,
    grant: PasskeyGrant,
    cookie: Option<Zeroizing<String>>,
}

impl Session {
    async fn retire(self) {
        let account_id = &self.grant.account_id;
        let net = self.core.net();
        let held = swap_cookie(net, account_id, text(self.cookie.as_ref()));
        let csrf = self.grant.csrf_token.as_deref();
        if let Err(err) = session::retire(self.core.api(), account_id, csrf).await {
            tracing::warn!("signin: the unused session was not ended: {err}");
        }
        swap_cookie(net, account_id, text(held.as_ref()));
    }
}

fn text(value: Option<&Zeroizing<String>>) -> Option<&str> {
    value.map(|v| v.as_str())
}

pub struct PendingPasskey {
    session: Session,
    passkey: PasskeyIdentity,
    email: String,
    remember: bool,
}

impl std::fmt::Debug for PendingPasskey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingPasskey").finish_non_exhaustive()
    }
}

fn account_of(credential: &Value) -> Option<String> {
    let handle = credential.pointer("/response/userHandle")?.as_str()?;
    let raw = URL_SAFE_NO_PAD.decode(handle).ok()?;
    uuid::Uuid::from_slice(&raw).ok().map(|id| id.to_string())
}

fn used_passkey(grant: &PasskeyGrant, rp_id: &Value, used: &Value) -> Option<PasskeyIdentity> {
    PasskeyIdentity::of_descriptor(&grant.descriptor).filter(|passkey| {
        *rp_id == *passkey.rp_id && passkeys::credential_id(passkey).is_some_and(|id| *used == *id)
    })
}

pub async fn sign_in(
    core: &Arc<Core>,
    request: PasskeyRequest<'_>,
    authenticator: &dyn Authenticator,
    cancel: watch::Receiver<bool>,
) -> Result<PasskeyOutcome, PasskeySignInError> {
    let challenge = api::login_init(core.api()).await?;
    let wanted = request.expect.map(str::to_owned).or_else(|| {
        let email = request.email?;
        let accounts = core.accounts().list();
        let known = accounts
            .into_iter()
            .find(|a| a.email.eq_ignore_ascii_case(email));
        known.map(|a| a.account_id)
    });
    let known = core.passkeys().latest(wanted.as_deref());
    let asserted = authenticator.get(&challenge.public_key, known).await?;
    if *cancel.borrow() {
        return Err(SignInError::Cancelled.into());
    }
    let account_id = account_of(&asserted.credential).ok_or(SignInError::UnexpectedResponse)?;
    if request.expect.is_some_and(|id| id != account_id) {
        return Err(SignInError::AccountMismatch.into());
    }
    let claim = Claim::new(core, &account_id);
    let used = asserted.credential["id"].clone();
    let answer = Answer {
        challenge_id: challenge.challenge_id,
        credential: asserted.credential,
    };
    let before = held_cookie(core.net(), &account_id);
    let grant = api::login_complete(core.api(), &account_id, &answer, request.remember)
        .await
        .inspect_err(|err| {
            if let (ApiError::Unauthorized(_), Some(id)) = (err, used.as_str()) {
                core.passkeys().drop_credential(id);
            }
        })?;
    let passkey = used_passkey(&grant, &challenge.public_key["rpId"], &used)
        .filter(|_| grant.account_id == account_id);
    let session = Session {
        core: core.clone(),
        claim,
        cookie: swap_cookie(core.net(), &account_id, text(before.as_ref())),
        grant,
    };
    let Some(passkey) = passkey else {
        session.retire().await;
        return Err(SignInError::UnexpectedResponse.into());
    };
    if *cancel.borrow() {
        session.retire().await;
        return Err(SignInError::Cancelled.into());
    }
    let pending = PendingPasskey {
        session,
        passkey,
        email: core
            .accounts()
            .by_id(&account_id)
            .map(|a| a.email)
            .unwrap_or_default(),
        remember: request.remember,
    };
    if let Some(secret) = asserted.secret
        && known.is_some()
        && known == pending.passkey.input()
    {
        return pending.open(&secret).await.map(PasskeyOutcome::SignedIn);
    }
    match passkeys::evaluate(authenticator, &pending.passkey).await {
        Err(_) if *cancel.borrow() => {
            pending.abandon().await;
            Err(SignInError::Cancelled.into())
        }
        Err(err) => {
            tracing::info!("signin: the passkey is needed once more: {err}");
            Ok(PasskeyOutcome::Again(Box::new(pending)))
        }
        Ok(secret) => pending
            .opened_by(secret)
            .await
            .map(PasskeyOutcome::SignedIn),
    }
}

impl PendingPasskey {
    pub async fn confirm(
        self: Box<Self>,
        authenticator: &dyn Authenticator,
    ) -> Result<SignedIn, (PasskeySignInError, Option<Box<Self>>)> {
        match passkeys::evaluate(authenticator, &self.passkey).await {
            Err(err) => Err((err.into(), Some(self))),
            Ok(secret) => self.opened_by(secret).await.map_err(|err| (err, None)),
        }
    }

    pub async fn abandon(self) {
        self.session.retire().await;
    }

    async fn opened_by(self, secret: Option<Secret>) -> Result<SignedIn, PasskeySignInError> {
        match secret {
            Some(secret) => self.open(&secret).await,
            None => {
                self.abandon().await;
                Err(SignInError::UnlockFailed.into())
            }
        }
    }

    async fn open(self, secret: &Secret) -> Result<SignedIn, PasskeySignInError> {
        let grant = &self.session.grant;
        let account_id = grant.account_id.clone();
        let opened = crate::keystore::passkey_unlock(
            &self.session.core,
            PasskeyUnlockArgs {
                account_id: &account_id,
                email: self.email.clone(),
                staged: &StagedPasskey {
                    descriptor: Some(grant.descriptor.clone()),
                    wrapper: Some(grant.wrapper.clone()),
                    master_key_id: grant.master_key_id.clone(),
                    head: None,
                    head_mac: None,
                    authority_signature: None,
                },
                passkey: &self.passkey,
                secret: secret.expose(),
                encrypted_private_key: &grant.encrypted_private_key,
            },
        );
        if !opened {
            self.abandon().await;
            return Err(SignInError::UnlockFailed.into());
        }
        let Self {
            session,
            passkey,
            email,
            remember,
        } = self;
        let Session {
            core,
            claim,
            grant,
            cookie,
        } = session;
        swap_cookie(core.net(), &account_id, text(cookie.as_ref()));
        core.auth().adopt_typed(
            &account_id,
            &grant.access_token,
            grant.token_type,
            Duration::from_secs(grant.expires_in_seconds),
            grant.csrf_token.as_deref(),
        );
        core.passkeys().remember(&account_id, &passkey);
        let ready = Ready {
            account_id,
            email,
            remember,
            server_half: grant.server_half.clone().map(Zeroizing::new),
        };
        enter(&core, ready, claim)
            .await
            .map_err(Failure::settle)
            .map_err(PasskeySignInError::from)
    }
}

#[cfg(test)]
mod tests;
