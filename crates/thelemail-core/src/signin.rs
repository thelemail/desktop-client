use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_keystore::{
    AccountScopedArgs, AuthScheme, EnrollPersistentArgs, GetPublicKeyResponse,
    OpaqueCompleteLoginUnlockArgs, OpaqueCompleteLoginUnlockResponse, OpaqueFinishAuthArgs,
    OpaqueFinishAuthResponse, OpaqueStartAuthArgs, PlainOkResponse,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::Core;
use crate::api::session::{self, CodeKind, LoginStep, SessionGrant, TwoFactorMethod};
use crate::api::{ApiError, ErrorCode, me};
use crate::proof::{self, ProofError};

const FINALIZE_ATTEMPTS: u32 = 3;
const FINALIZE_RETRY: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignInError {
    #[error("wrong credentials")]
    WrongCredentials,
    #[error("account origin unavailable")]
    OriginUnavailable,
    #[error("rate limited")]
    RateLimited,
    #[error("server busy")]
    Busy,
    #[error("proof failed")]
    ProofFailed,
    #[error("sign-in failed ({0})")]
    Http(u16),
    #[error("sign-in failed")]
    Failed,
    #[error("unexpected response")]
    UnexpectedResponse,
    #[error("sign-in interrupted")]
    Interrupted,
    #[error("unlock failed")]
    UnlockFailed,
    #[error("legacy sign-in")]
    Legacy,
    #[error("another account")]
    AccountMismatch,
    #[error("no free slot")]
    NoSlot,
    #[error("cancelled")]
    Cancelled,
    #[error("code rejected")]
    CodeRejected,
    #[error("challenge expired")]
    ChallengeExpired,
}

impl SignInError {
    fn from_api(err: &ApiError) -> Self {
        if err.code() == Some(&ErrorCode::AuthOriginUnavailable) {
            return Self::OriginUnavailable;
        }
        match err {
            ApiError::Unauthorized(_) => Self::WrongCredentials,
            ApiError::RateLimited { .. } => Self::RateLimited,
            ApiError::Server { status: 503, .. } => Self::Busy,
            ApiError::Validation { status: 422, body }
                if body
                    .as_ref()
                    .is_some_and(|b| b.code.as_str().starts_with("proof_")) =>
            {
                Self::ProofFailed
            }
            ApiError::Decode(_) => Self::UnexpectedResponse,
            _ => err.status().map_or(Self::Failed, Self::Http),
        }
    }

    fn from_two_factor(err: &ApiError) -> Self {
        match err {
            ApiError::Unauthorized(_) => Self::CodeRejected,
            ApiError::NotFound(_) => Self::ChallengeExpired,
            ApiError::Status { status: 410, .. } => Self::ChallengeExpired,
            _ => Self::from_api(err),
        }
    }
}

enum Failure {
    Api(ApiError),
    Sign(SignInError),
}

impl From<SignInError> for Failure {
    fn from(err: SignInError) -> Self {
        Self::Sign(err)
    }
}

impl Failure {
    fn settle(self) -> SignInError {
        match self {
            Self::Api(err) => SignInError::from_api(&err),
            Self::Sign(err) => err,
        }
    }
}

pub struct Credentials {
    pub email: String,
    pub password: Zeroizing<String>,
    pub remember: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub account_id: String,
    pub slot: u8,
    pub email: String,
}

pub enum Outcome {
    SignedIn(SignedIn),
    TwoFactor(Pending),
}

struct Claim {
    core: Arc<Core>,
    account_id: String,
    held: bool,
}

impl Claim {
    fn new(core: &Arc<Core>, account_id: &str) -> Self {
        let live = core.accounts().by_id(account_id).is_some() || core.auth().has_token(account_id);
        Self {
            core: core.clone(),
            account_id: account_id.to_owned(),
            held: !live,
        }
    }

    fn settle(&mut self) {
        self.held = false;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.held {
            self.core.auth().dpop().discard(&self.account_id);
        }
    }
}

pub struct Pending {
    core: Arc<Core>,
    account_id: String,
    claim: Claim,
    operation_id: String,
    pending_token: Zeroizing<String>,
    methods: Vec<TwoFactorMethod>,
    email: String,
    remember: bool,
    expires_at: Instant,
    spent: bool,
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

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    pub fn same_challenge(&self, other: &Self) -> bool {
        *self.pending_token == *other.pending_token
    }

    fn spend(&mut self) {
        if !self.spent {
            self.spent = true;
            self.core.keystore().abandon(&self.operation_id);
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.spend();
    }
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("methods", &self.methods)
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

struct Operation<'a> {
    core: &'a Core,
    id: String,
    held: bool,
}

impl Operation<'_> {
    fn keep(mut self) -> String {
        self.held = false;
        std::mem::take(&mut self.id)
    }
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.held {
            self.core.keystore().abandon(&self.id);
        }
    }
}

fn check(cancel: &watch::Receiver<bool>) -> Result<(), Failure> {
    if *cancel.borrow() {
        Err(SignInError::Cancelled.into())
    } else {
        Ok(())
    }
}

pub async fn sign_in(
    core: &Arc<Core>,
    credentials: &Credentials,
    expect: Option<&str>,
    cancel: watch::Receiver<bool>,
    verifying: &(dyn Fn(bool) + Send + Sync),
) -> Result<Outcome, SignInError> {
    match attempt(core, credentials, expect, &cancel, verifying).await {
        Err(Failure::Api(err)) if proof::is_restartable(&err) => {
            attempt(core, credentials, expect, &cancel, verifying)
                .await
                .map_err(Failure::settle)
        }
        other => other.map_err(Failure::settle),
    }
}

async fn attempt(
    core: &Arc<Core>,
    credentials: &Credentials,
    expect: Option<&str>,
    cancel: &watch::Receiver<bool>,
    verifying: &(dyn Fn(bool) + Send + Sync),
) -> Result<Outcome, Failure> {
    check(cancel)?;
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: credentials.password.as_str().to_owned(),
            email: Some(credentials.email.clone()),
            recovery: false,
        })
        .await
        .map_err(|_| SignInError::Failed)?;
    let operation = Operation {
        core,
        id: start.operation_id,
        held: true,
    };
    check(cancel)?;
    let init = session::login_init(core.api(), &credentials.email, &start.ke1)
        .await
        .map_err(Failure::Api)?;
    let Some((account_id, ke2)) = init.opaque() else {
        return Err(SignInError::Legacy.into());
    };
    if expect.is_some_and(|id| id != account_id) {
        return Err(SignInError::AccountMismatch.into());
    }
    let mut claim = Claim::new(core, account_id);
    let proof = match &init.proof_challenge {
        Some(challenge) => {
            verifying(true);
            let solved = proof::solve(challenge, cancel.clone()).await;
            verifying(false);
            Some(solved.map_err(|err| match err {
                ProofError::Cancelled => SignInError::Cancelled,
                ProofError::Failed => SignInError::ProofFailed,
            })?)
        }
        None => None,
    };
    check(cancel)?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: operation.id.clone(),
            account_id: account_id.to_owned(),
            ke2: ke2.to_owned(),
            recovery: false,
        })
        .await;
    let ke3 = match finished {
        OpaqueFinishAuthResponse::Ok { ke3, .. } => Zeroizing::new(ke3),
        OpaqueFinishAuthResponse::Err {
            code: "invalid_credentials",
            ..
        } => return Err(SignInError::WrongCredentials.into()),
        OpaqueFinishAuthResponse::Err {
            code: "no_pending_operation",
            ..
        } => return Err(SignInError::Interrupted.into()),
        OpaqueFinishAuthResponse::Err { .. } => return Err(SignInError::Failed.into()),
    };
    check(cancel)?;
    let step = session::login_complete(
        core.api(),
        account_id,
        &init.challenge_id,
        &ke3,
        credentials.remember,
        proof.as_deref().map(String::as_str),
    )
    .await
    .map_err(Failure::Api)?;
    match step {
        LoginStep::TwoFactor(two_factor) => {
            let pending = Pending {
                core: core.clone(),
                account_id: account_id.to_owned(),
                claim,
                pending_token: Zeroizing::new(two_factor.pending_token.clone()),
                methods: two_factor.methods.clone(),
                email: credentials.email.clone(),
                remember: credentials.remember,
                expires_at: crate::deadline::after(Duration::from_secs(
                    two_factor.expires_in_seconds,
                )),
                operation_id: operation.keep(),
                spent: false,
            };
            if *cancel.borrow() {
                return Err(SignInError::Cancelled.into());
            }
            Ok(Outcome::TwoFactor(pending))
        }
        LoginStep::Grant(grant) => {
            let signed = finish(
                core,
                &grant,
                &operation.id,
                &credentials.email,
                credentials.remember,
            )
            .await?;
            claim.settle();
            Ok(Outcome::SignedIn(signed))
        }
    }
}

pub async fn verify_two_factor(
    pending: &mut Pending,
    kind: CodeKind,
    code: &str,
) -> Result<SignedIn, SignInError> {
    if pending.spent || pending.is_expired() {
        pending.spend();
        return Err(SignInError::ChallengeExpired);
    }
    let core = pending.core.clone();
    let grant = session::verify_two_factor(
        core.api(),
        &pending.account_id,
        kind,
        &pending.pending_token,
        code,
        pending.remember,
    )
    .await;
    settle(pending, grant).await
}

pub async fn key_challenge(pending: &mut Pending) -> Result<serde_json::Value, SignInError> {
    if pending.spent || pending.is_expired() {
        pending.spend();
        return Err(SignInError::ChallengeExpired);
    }
    let core = pending.core.clone();
    crate::api::twofactor::webauthn_login_init(core.api(), &pending.pending_token)
        .await
        .map(|options| options.public_key)
        .map_err(|err| SignInError::from_two_factor(&err))
}

pub async fn verify_two_factor_key(
    pending: &mut Pending,
    credential: &serde_json::Value,
) -> Result<SignedIn, SignInError> {
    if pending.spent || pending.is_expired() {
        pending.spend();
        return Err(SignInError::ChallengeExpired);
    }
    let core = pending.core.clone();
    let grant = crate::api::twofactor::webauthn_login_verify::<SessionGrant>(
        core.api(),
        Some(&pending.account_id),
        &pending.pending_token,
        credential,
        pending.remember,
    )
    .await;
    settle(pending, grant).await
}

async fn settle(
    pending: &mut Pending,
    grant: Result<SessionGrant, ApiError>,
) -> Result<SignedIn, SignInError> {
    let grant = match grant.map_err(|err| SignInError::from_two_factor(&err)) {
        Ok(grant) => grant,
        Err(SignInError::CodeRejected) => return Err(SignInError::CodeRejected),
        Err(err) => {
            pending.spend();
            return Err(err);
        }
    };
    let core = pending.core.clone();
    let result = finish(
        &core,
        &grant,
        &pending.operation_id,
        &pending.email,
        pending.remember,
    )
    .await
    .map_err(Failure::settle);
    if result.is_ok() {
        pending.claim.settle();
    }
    pending.spend();
    result
}

async fn finish(
    core: &Arc<Core>,
    grant: &SessionGrant,
    operation_id: &str,
    email: &str,
    remember: bool,
) -> Result<SignedIn, Failure> {
    if !grant.is_complete() || crate::ids::account_id(&grant.account_id).is_err() {
        return Err(SignInError::UnexpectedResponse.into());
    }
    let account_id = grant.account_id.as_str();
    core.auth().adopt_typed(
        account_id,
        &grant.access_token,
        grant.token_type,
        Duration::from_secs(grant.expires_in_seconds),
        grant.csrf_token.as_deref(),
    );
    let unlocked = crate::keystore::opaque_complete_login_unlock(
        core,
        OpaqueCompleteLoginUnlockArgs {
            operation_id: operation_id.to_owned(),
            account_id: account_id.to_owned(),
            encrypted_private_key: grant.encrypted_private_key.clone(),
            wrapped_master_key: grant.wrapped_master_key.clone(),
            master_key_id: grant.master_key_id.clone(),
            opaque_params_version: grant.opaque_params_version.unwrap_or(1),
            server_auth_scheme: if grant.staged {
                AuthScheme::SrpV1
            } else {
                AuthScheme::OpaqueV1
            },
        },
    )
    .await;
    let unlocked_email = match unlocked {
        Ok(OpaqueCompleteLoginUnlockResponse::Ok { email, .. }) => email,
        Ok(OpaqueCompleteLoginUnlockResponse::Err {
            code: "no_pending_operation",
            ..
        }) => {
            core.auth().forget(account_id);
            return Err(SignInError::Interrupted.into());
        }
        Ok(OpaqueCompleteLoginUnlockResponse::Err { .. }) | Err(_) => {
            core.auth().forget(account_id);
            return Err(SignInError::UnlockFailed.into());
        }
    };
    if grant.staged
        && let Some(token) = grant.migration_finalize_grant.as_deref()
    {
        finalize_staged(core, account_id, token, &grant.master_key_id).await?;
    }
    if remember {
        remember_session(core, account_id, grant.server_half.clone()).await;
    }
    crate::account::load_profile(core, account_id).await;
    let email = core
        .account()
        .profile(account_id)
        .data()
        .map(|me| me.email.clone())
        .filter(|e| !e.is_empty())
        .or_else(|| Some(unlocked_email).filter(|e| !e.is_empty()))
        .unwrap_or_else(|| email.to_owned());
    let slot = match core.accounts().by_id(account_id) {
        Some(mut existing) => {
            existing.email.clone_from(&email);
            existing.last_active_at = crate::accounts::now_ms();
            let slot = existing.slot;
            core.accounts().upsert(existing);
            slot
        }
        None => match core.accounts().add(account_id, &email) {
            Some(record) => record.slot,
            None => {
                crate::keystore::lock(core, account_id);
                core.auth().forget(account_id);
                return Err(SignInError::NoSlot.into());
            }
        },
    };
    core.accounts().activate(account_id);
    Ok(SignedIn {
        account_id: account_id.to_owned(),
        slot,
        email,
    })
}

async fn remember_session(core: &Arc<Core>, account_id: &str, server_half: Option<String>) {
    let saving = core.clone();
    let id = account_id.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        crate::keystore::enroll_persistent(
            &saving,
            EnrollPersistentArgs {
                account_id: id.clone(),
                server_half,
            },
        );
        crate::session::persist(&saving, &id)
    })
    .await;
    match saved {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => tracing::warn!("signin: no session cookie to remember"),
        Ok(Err(err)) => tracing::warn!("signin: remembering the session failed: {err}"),
        Err(err) => tracing::warn!("signin: remembering the session failed: {err}"),
    }
}

async fn finalize_staged(
    core: &Arc<Core>,
    account_id: &str,
    token: &str,
    master_key_id: &str,
) -> Result<(), Failure> {
    if !key_is_published(core, account_id).await {
        crate::keystore::lock(core, account_id);
        core.auth().forget(account_id);
        tracing::error!("signin: staged key does not match the published key");
        return Err(SignInError::UnlockFailed.into());
    }
    let finalized = match finalize_migration(core, token).await {
        Ok(()) => true,
        Err(err) => {
            tracing::warn!("signin: migration finalize failed: {err}");
            server_finalized(core, account_id, master_key_id).await
        }
    };
    if finalized {
        let promoted = crate::keystore::migration_finalized(
            core,
            AccountScopedArgs {
                account_id: account_id.to_owned(),
            },
        )
        .await;
        if !matches!(promoted, Ok(PlainOkResponse::Ok { .. })) {
            tracing::warn!("signin: vault promotion failed");
        }
    }
    Ok(())
}

async fn key_is_published(core: &Arc<Core>, account_id: &str) -> bool {
    let Ok(me) = me::get(core.api(), account_id).await else {
        return false;
    };
    match core.keystore().get_public_key(account_id) {
        GetPublicKeyResponse::Ok { fingerprint, .. } => {
            hex::encode(fingerprint) == me.key_fingerprint.to_lowercase()
        }
        GetPublicKeyResponse::Err { .. } => false,
    }
}

async fn finalize_migration(core: &Arc<Core>, token: &str) -> Result<(), ApiError> {
    let mut attempt = 1;
    loop {
        match session::migration_finalize(core.api(), token).await {
            Ok(()) => return Ok(()),
            Err(err)
                if attempt >= FINALIZE_ATTEMPTS
                    || err.status().is_some_and(|s| (400..500).contains(&s)) =>
            {
                return Err(err);
            }
            Err(_) => {
                tokio::time::sleep(FINALIZE_RETRY * attempt).await;
                attempt += 1;
            }
        }
    }
}

async fn server_finalized(core: &Arc<Core>, account_id: &str, master_key_id: &str) -> bool {
    match session::migration_status(core.api(), account_id).await {
        Ok(status) => {
            status.auth_scheme == "opaque_v1"
                && status.migration_state.is_none()
                && status.master_key_id.as_deref() == Some(master_key_id)
        }
        Err(err) => {
            tracing::warn!("signin: migration status unavailable: {err}");
            false
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StepUpError {
    #[error("sign-in upgrade needed")]
    Upgrade,
    #[error("wrong password")]
    Password,
    #[error("code not verified")]
    NotVerified,
    #[error("locked")]
    Locked,
    #[error("network")]
    Network,
}

impl StepUpError {
    fn from_api(err: &ApiError, with_code: bool) -> Self {
        match err {
            ApiError::Conflict(_) => Self::Upgrade,
            ApiError::Unauthorized(_) if with_code => Self::NotVerified,
            ApiError::Unauthorized(_) => Self::Password,
            ApiError::RateLimited { .. } => Self::Locked,
            _ => Self::Network,
        }
    }
}

pub(crate) enum Reauth {
    Upgrade,
    Keystore,
    Password,
    Init(ApiError),
    Confirm(ApiError),
}

pub(crate) async fn opaque_reauth<T, I, IFut, C, CFut>(
    core: &Arc<Core>,
    account_id: &str,
    password: &Zeroizing<String>,
    init: I,
    confirm: C,
) -> Result<T, Reauth>
where
    I: FnOnce(String) -> IFut,
    IFut: Future<Output = Result<(String, String), ApiError>>,
    C: FnOnce(String, Zeroizing<String>) -> CFut,
    CFut: Future<Output = Result<T, ApiError>>,
{
    let opaque = crate::keystore::status(core)
        .accounts
        .iter()
        .any(|a| a.account_id == account_id && a.auth_scheme == AuthScheme::OpaqueV1);
    if !opaque {
        return Err(Reauth::Upgrade);
    }
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: password.as_str().to_owned(),
            email: None,
            recovery: false,
        })
        .await
        .map_err(|_| Reauth::Keystore)?;
    let operation = Operation {
        core,
        id: start.operation_id,
        held: true,
    };
    let (challenge_id, ke2) = init(start.ke1).await.map_err(Reauth::Init)?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: operation.id.clone(),
            account_id: account_id.to_owned(),
            ke2,
            recovery: false,
        })
        .await;
    let OpaqueFinishAuthResponse::Ok { ke3, .. } = finished else {
        return Err(Reauth::Password);
    };
    let confirmed = confirm(challenge_id, Zeroizing::new(ke3))
        .await
        .map_err(Reauth::Confirm);
    drop(operation);
    confirmed
}

pub async fn step_up(
    core: &Arc<Core>,
    account_id: &str,
    password: &Zeroizing<String>,
    proof: Option<crate::api::twofactor::Proof>,
) -> Result<(), StepUpError> {
    let with_code = proof.is_some();
    let rotated = opaque_reauth(
        core,
        account_id,
        password,
        |ke1| async move {
            let init = session::step_up_init(core.api(), account_id, &ke1).await?;
            Ok((init.challenge_id, init.ke2))
        },
        |challenge_id, ke3| async move {
            session::step_up_confirm(core.api(), account_id, &challenge_id, &ke3, proof.as_ref())
                .await
        },
    )
    .await
    .map_err(|failure| match failure {
        Reauth::Upgrade => StepUpError::Upgrade,
        Reauth::Keystore => StepUpError::Network,
        Reauth::Password => StepUpError::Password,
        Reauth::Init(err) => StepUpError::from_api(&err, false),
        Reauth::Confirm(err) => StepUpError::from_api(&err, with_code),
    })?;
    if rotated.account_id != account_id {
        return Err(StepUpError::Network);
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

#[cfg(test)]
pub(crate) mod tests;
