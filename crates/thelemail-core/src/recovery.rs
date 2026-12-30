pub mod kit;
pub mod offline;
pub mod phrase;

use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_keystore::{
    OpaqueCompleteRecoveryUnlockArgs, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse,
    OpaqueFinishCredentialResetArgs, OpaquePrepareCredentialResetArgs,
    OpaqueRecoverySetupFinishArgs, OpaqueRecoverySetupStartArgs, OpaqueRecoverySetupStartResponse,
    OpaqueStartAuthArgs, PlainOkResponse, RegistrationRequestResponse, RewrapResponse,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::Core;
use crate::api::recovery::{self, RecoveryGrant, RecoveryStep, Rewrapped};
use crate::api::session::{CodeKind, TwoFactorMethod};
use crate::api::{ApiError, ErrorCode};
use crate::productkeys::{self, Blocked};

pub const MAX_CODE_FAILURES: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryError {
    #[error("phrase not accepted")]
    WrongPhrase,
    #[error("phrase uses the previous sign-in system")]
    Legacy,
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
    #[error("cancelled")]
    Cancelled,
}

fn rewrapped(response: RewrapResponse) -> Option<Rewrapped> {
    match response {
        RewrapResponse::Ok {
            opaque_record,
            wrapped_master_key,
            master_key_id,
            opaque_params_version,
            ..
        } => Some(Rewrapped {
            opaque_record,
            wrapped_master_key,
            master_key_id,
            opaque_params_version,
        }),
        RewrapResponse::Err { .. } => None,
    }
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
    if !phrase::is_valid(phrase, phrase::WORDS) {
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
    let init = recovery::opaque_init(core.api(), email, &start.ke1)
        .await
        .map_err(|err| phrase_failure(&err))?;
    let Some((account_id, ke2)) = init.opaque() else {
        return Err(RecoveryError::Legacy);
    };
    check(&cancel)?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: held.operation_id.clone(),
            account_id: account_id.to_owned(),
            ke2: ke2.to_owned(),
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
    let step = recovery::opaque_complete(core.api(), &init.challenge_id, &ke3)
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
            held,
        })),
        RecoveryStep::Grant(grant) => unlock(held, email, &grant).map(Outcome::Unlocked),
    }
}

fn unlock(mut held: Held, email: &str, grant: &RecoveryGrant) -> Result<Ready, RecoveryError> {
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
    unlock(held, &pending.email, &grant)
}

fn reset_failure(err: &ApiError) -> RecoveryError {
    match err {
        ApiError::Unauthorized(_) => RecoveryError::ResetExpired,
        _ => RecoveryError::ResetFailed,
    }
}

pub async fn reset_password(
    mut ready: Ready,
    new_password: &Zeroizing<String>,
) -> Result<String, RecoveryError> {
    let core = ready.held.core.clone();
    let result = reset(&core, &ready, new_password).await;
    ready.held.release();
    core.keystore().discard_recovery();
    result.map(|()| ready.email.clone())
}

async fn reset(
    core: &Arc<Core>,
    ready: &Ready,
    new_password: &Zeroizing<String>,
) -> Result<(), RecoveryError> {
    if ready.is_expired() {
        return Err(RecoveryError::ResetExpired);
    }
    let operation_id = ready.held.operation_id.clone();
    let prepared = core
        .keystore()
        .opaque_prepare_credential_reset(OpaquePrepareCredentialResetArgs {
            operation_id: operation_id.clone(),
            new_password: new_password.as_str().to_owned(),
        })
        .await;
    let RegistrationRequestResponse::Ok {
        registration_request,
        ..
    } = prepared
    else {
        return Err(RecoveryError::ResetExpired);
    };
    let registration_response =
        recovery::reset_registration_init(core.api(), &ready.reset_token, &registration_request)
            .await
            .map_err(|err| reset_failure(&err))?;
    let finished = core
        .keystore()
        .opaque_finish_credential_reset(OpaqueFinishCredentialResetArgs {
            operation_id,
            registration_response,
        })
        .await;
    let rewrapped = rewrapped(finished).ok_or(RecoveryError::ResetExpired)?;
    recovery::reset_opaque(core.api(), &ready.reset_token, &rewrapped)
        .await
        .map_err(|err| reset_failure(&err))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SetupError {
    #[error(transparent)]
    Head(#[from] Blocked),
    #[error("vault locked")]
    Locked,
    #[error("confirmation needed")]
    ConfirmNeeded,
    #[error("setup failed")]
    Failed,
}

impl SetupError {
    fn from_api(err: &ApiError) -> Self {
        match err.code() {
            Some(ErrorCode::ReauthenticationRequired | ErrorCode::StepUpRequired) => {
                Self::ConfirmNeeded
            }
            _ if matches!(err, ApiError::SessionLost) => Self::ConfirmNeeded,
            _ => Self::Failed,
        }
    }
}

pub struct Setup {
    account_id: String,
    words: Vec<Zeroizing<String>>,
    rewrapped: Rewrapped,
}

impl Setup {
    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn words(&self) -> &[Zeroizing<String>] {
        &self.words
    }

    pub fn phrase(&self) -> Zeroizing<String> {
        phrase::join(&self.words)
    }
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

pub async fn setup_start(core: &Arc<Core>, account_id: &str) -> Result<Setup, SetupError> {
    productkeys::require_confirmed(core, account_id).await?;
    let started = core
        .keystore()
        .opaque_recovery_setup_start(OpaqueRecoverySetupStartArgs {
            account_id: account_id.to_owned(),
        })
        .await;
    let (operation_id, phrase, registration_request) = match started {
        OpaqueRecoverySetupStartResponse::Ok {
            operation_id,
            phrase,
            registration_request,
            ..
        } => (operation_id, Zeroizing::new(phrase), registration_request),
        OpaqueRecoverySetupStartResponse::Err { code: "locked", .. } => {
            return Err(SetupError::Locked);
        }
        OpaqueRecoverySetupStartResponse::Err { .. } => return Err(SetupError::Failed),
    };
    let mut held = Held {
        core: core.clone(),
        operation_id,
        live: true,
    };
    let words: Vec<Zeroizing<String>> = phrase
        .split(' ')
        .map(|w| Zeroizing::new(w.to_owned()))
        .collect();
    if !phrase::is_valid(&phrase, phrase::WORDS) {
        return Err(SetupError::Failed);
    }
    let registration_response =
        recovery::setup_registration_init(core.api(), account_id, &registration_request)
            .await
            .map_err(|err| SetupError::from_api(&err))?;
    let finished = core
        .keystore()
        .opaque_recovery_setup_finish(OpaqueRecoverySetupFinishArgs {
            account_id: account_id.to_owned(),
            operation_id: held.operation_id.clone(),
            registration_response,
        })
        .await;
    held.live = false;
    let rewrapped = match finished {
        RewrapResponse::Err { code: "locked", .. } => return Err(SetupError::Locked),
        other => rewrapped(other).ok_or(SetupError::Failed)?,
    };
    Ok(Setup {
        account_id: account_id.to_owned(),
        words,
        rewrapped,
    })
}

pub async fn setup_commit(core: &Arc<Core>, setup: &Setup) -> Result<(), SetupError> {
    recovery::setup_opaque(core.api(), &setup.account_id, &setup.rewrapped)
        .await
        .map_err(|err| SetupError::from_api(&err))?;
    mark_enabled(core, &setup.account_id);
    Ok(())
}

fn mark_enabled(core: &Core, account_id: &str) {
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
