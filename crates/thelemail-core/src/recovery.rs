pub mod kit;
pub mod offline;
pub mod phrase;

use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_keystore::{
    OpaqueCompleteRecoveryUnlockArgs, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse,
    OpaqueStartAuthArgs, PlainOkResponse,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::Core;
use crate::api::ApiError;
use crate::api::recovery::{self, RecoveryGrant, RecoveryStep};
use crate::api::session::{CodeKind, TwoFactorMethod};
use crate::credential_migration::{self, ChangeError, Step};

pub const MAX_CODE_FAILURES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryError {
    #[error("phrase not accepted")]
    WrongPhrase,
    #[error("recovery unavailable")]
    Unavailable,
    #[error("code rejected")]
    CodeRejected,
    #[error("challenge expired")]
    ChallengeExpired,
    #[error("code not verified")]
    CodeFailed,
    #[error("reset expired")]
    ResetExpired,
    #[error("reset failed")]
    ResetFailed,
    #[error("reset was not confirmed")]
    ResetUnconfirmed,
    #[error("cancelled")]
    Cancelled,
}

struct Held {
    core: Arc<Core>,
    operation_id: String,
    live: bool,
}

impl Held {
    fn release(&mut self) {
        if self.live {
            self.live = false;
            self.core.keystore().abandon(&self.operation_id);
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.release();
    }
}

pub enum Outcome {
    TwoFactor(Pending),
    Unlocked(Ready),
}

pub struct Pending {
    held: Held,
    account_id: String,
    pending_token: Zeroizing<String>,
    methods: Vec<TwoFactorMethod>,
    email: String,
    expires_at: Instant,
    failures: u32,
}

impl Pending {
    pub fn methods(&self) -> &[TwoFactorMethod] {
        &self.methods
    }

    pub fn email(&self) -> &str {
        &self.email
    }

    pub fn expires_at(&self) -> Instant {
        self.expires_at
    }

    pub fn is_spent(&self) -> bool {
        !self.held.live || Instant::now() >= self.expires_at
    }
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("methods", &self.methods)
            .finish_non_exhaustive()
    }
}

pub struct Ready {
    held: Held,
    account_id: String,
    email: String,
    reset_token: Zeroizing<String>,
    expires_at: Instant,
}

impl Ready {
    pub fn email(&self) -> &str {
        &self.email
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }
}

impl std::fmt::Debug for Ready {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ready").finish_non_exhaustive()
    }
}

fn check(cancel: &watch::Receiver<bool>) -> Result<(), RecoveryError> {
    if *cancel.borrow() {
        Err(RecoveryError::Cancelled)
    } else {
        Ok(())
    }
}

fn phrase_failure(err: &ApiError) -> RecoveryError {
    match err {
        ApiError::Unauthorized(_) => RecoveryError::WrongPhrase,
        _ => RecoveryError::Unavailable,
    }
}

pub async fn verify_phrase(
    core: &Arc<Core>,
    email: &str,
    phrase: &Zeroizing<String>,
    cancel: watch::Receiver<bool>,
) -> Result<Outcome, RecoveryError> {
    if !phrase::is_complete(phrase) {
        return Err(RecoveryError::WrongPhrase);
    }
    check(&cancel)?;
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: phrase.as_str().to_owned(),
            email: Some(email.to_owned()),
            recovery: true,
        })
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let held = Held {
        core: core.clone(),
        operation_id: start.operation_id,
        live: true,
    };
    check(&cancel)?;
    let init = recovery::init(core.api(), email, &start.ke1)
        .await
        .map_err(|err| phrase_failure(&err))?;
    check(&cancel)?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: held.operation_id.clone(),
            account_id: init.account_id.clone(),
            ke2: init.ke2,
            recovery: true,
        })
        .await;
    let ke3 = match finished {
        OpaqueFinishAuthResponse::Ok { ke3, .. } => Zeroizing::new(ke3),
        OpaqueFinishAuthResponse::Err {
            code: "invalid_credentials",
            ..
        } => return Err(RecoveryError::WrongPhrase),
        OpaqueFinishAuthResponse::Err { .. } => return Err(RecoveryError::Unavailable),
    };
    check(&cancel)?;
    let step = recovery::complete(core.api(), &init.challenge_id, &ke3)
        .await
        .map_err(|err| phrase_failure(&err))?;
    check(&cancel)?;
    match step {
        RecoveryStep::TwoFactor(two_factor) => Ok(Outcome::TwoFactor(Pending {
            pending_token: Zeroizing::new(two_factor.pending_token.clone()),
            methods: two_factor.methods.clone(),
            email: email.to_owned(),
            expires_at: crate::deadline::after(Duration::from_secs(two_factor.expires_in_seconds)),
            failures: 0,
            account_id: init.account_id,
            held,
        })),
        RecoveryStep::Grant(grant) => {
            unlock(held, init.account_id, email, &grant).map(Outcome::Unlocked)
        }
    }
}

fn unlock(
    mut held: Held,
    account_id: String,
    email: &str,
    grant: &RecoveryGrant,
) -> Result<Ready, RecoveryError> {
    if !grant.is_complete() {
        return Err(RecoveryError::WrongPhrase);
    }
    let unlocked =
        held.core
            .keystore()
            .opaque_complete_recovery_unlock(OpaqueCompleteRecoveryUnlockArgs {
                operation_id: held.operation_id.clone(),
                encrypted_private_key: grant.encrypted_private_key.clone(),
                wrapped_master_key: grant.wrapped_master_key.clone(),
            });
    if !matches!(unlocked, PlainOkResponse::Ok { .. }) {
        held.release();
        return Err(RecoveryError::WrongPhrase);
    }
    let lifetime = Duration::from_secs(grant.reset_token_expires_in_seconds.max(1));
    Ok(Ready {
        held,
        account_id,
        email: email.to_owned(),
        reset_token: Zeroizing::new(grant.reset_token.clone()),
        expires_at: crate::deadline::after(lifetime),
    })
}

pub async fn verify_two_factor(
    pending: &mut Pending,
    kind: CodeKind,
    code: &str,
) -> Result<Ready, RecoveryError> {
    if pending.is_spent() {
        pending.held.release();
        return Err(RecoveryError::ChallengeExpired);
    }
    let code = match kind {
        CodeKind::Totp => Zeroizing::new(code.trim().to_owned()),
        CodeKind::Backup => Zeroizing::new(code.trim().to_uppercase()),
    };
    let core = pending.held.core.clone();
    let verified =
        recovery::verify_two_factor(core.api(), kind, &pending.pending_token, &code).await;
    settle(pending, verified)
}

pub async fn key_challenge(pending: &mut Pending) -> Result<serde_json::Value, RecoveryError> {
    if pending.is_spent() {
        pending.held.release();
        return Err(RecoveryError::ChallengeExpired);
    }
    let core = pending.held.core.clone();
    match crate::api::twofactor::webauthn_login_init(core.api(), &pending.pending_token).await {
        Ok(options) => Ok(options.public_key),
        Err(ApiError::NotFound(_) | ApiError::Status { status: 410, .. }) => {
            pending.held.release();
            Err(RecoveryError::ChallengeExpired)
        }
        Err(_) => Err(RecoveryError::CodeFailed),
    }
}

pub async fn verify_two_factor_key(
    pending: &mut Pending,
    credential: &serde_json::Value,
) -> Result<Ready, RecoveryError> {
    if pending.is_spent() {
        pending.held.release();
        return Err(RecoveryError::ChallengeExpired);
    }
    let core = pending.held.core.clone();
    let verified = crate::api::twofactor::webauthn_login_verify(
        core.api(),
        None,
        &pending.pending_token,
        credential,
        false,
    )
    .await;
    settle(pending, verified)
}

fn settle(
    pending: &mut Pending,
    verified: Result<recovery::RecoveryGrant, ApiError>,
) -> Result<Ready, RecoveryError> {
    let core = pending.held.core.clone();
    let grant = match verified {
        Ok(grant) => grant,
        Err(ApiError::Unauthorized(_)) => {
            pending.failures += 1;
            if pending.failures >= MAX_CODE_FAILURES {
                pending.held.release();
                return Err(RecoveryError::ChallengeExpired);
            }
            return Err(RecoveryError::CodeRejected);
        }
        Err(ApiError::NotFound(_) | ApiError::Status { status: 410, .. }) => {
            pending.held.release();
            return Err(RecoveryError::ChallengeExpired);
        }
        Err(_) => return Err(RecoveryError::CodeFailed),
    };
    let held = Held {
        live: std::mem::replace(&mut pending.held.live, false),
        core,
        operation_id: pending.held.operation_id.clone(),
    };
    unlock(held, pending.account_id.clone(), &pending.email, &grant)
}

fn reset_failure(err: ChangeError) -> RecoveryError {
    match err {
        ChangeError::Expired | ChangeError::Locked => RecoveryError::ResetExpired,
        ChangeError::Unconfirmed => RecoveryError::ResetUnconfirmed,
        _ => RecoveryError::ResetFailed,
    }
}

pub async fn reset_password(
    mut ready: Ready,
    new_password: &Zeroizing<String>,
    progress: &(dyn Fn(Step) + Send + Sync),
) -> Result<String, RecoveryError> {
    if ready.is_expired() {
        return Err(RecoveryError::ResetExpired);
    }
    let result = credential_migration::reset_by_recovery(
        &ready.held.core,
        &ready.account_id,
        &ready.reset_token,
        new_password,
        progress,
    )
    .await;
    ready.held.release();
    result.map(|()| ready.email.clone()).map_err(reset_failure)
}

pub fn mark_enabled(core: &Core, account_id: &str) {
    core.account().mark_recovery_enabled(account_id);
    if let Some(mut verdict) = core
        .accounts()
        .by_id(account_id)
        .and_then(|record| record.verdict)
    {
        verdict.recovery_enabled = Some(true);
        core.accounts().set_verdict(account_id, verdict);
    }
}

#[cfg(test)]
mod tests;
