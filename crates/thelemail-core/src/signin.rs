use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_keystore::{
    AuthScheme, EnrollPersistentArgs, OpaqueCompleteLoginUnlockArgs,
    OpaqueCompleteLoginUnlockResponse, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse,
    OpaqueStartAuthArgs,
};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::Core;
use crate::api::credential_migrations::TargetProof;
use crate::api::session::{self, CodeKind, LoginStep, SessionGrant, TwoFactorMethod};
use crate::api::{ApiError, ErrorCode};
use crate::credential_migration::{self, CodeError};
use crate::proof::{self, ProofError};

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

struct Ready {
    account_id: String,
    email: String,
    remember: bool,
    server_half: Option<Zeroizing<String>>,
}

struct LoginFactor {
    account_id: String,
    claim: Claim,
    operation_id: String,
    pending_token: Zeroizing<String>,
    password: Zeroizing<String>,
    remember: bool,
}

struct UpgradeFactor {
    claim: Claim,
    migration: Box<credential_migration::Pending>,
    ready: Ready,
}

enum Stage {
    Login(LoginFactor),
    Upgrade(Box<UpgradeFactor>),
}

pub struct Pending {
    core: Arc<Core>,
    methods: Vec<TwoFactorMethod>,
    email: String,
    expires_at: Instant,
    stage: Option<Stage>,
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

    pub fn is_upgrade(&self) -> bool {
        matches!(self.stage, Some(Stage::Upgrade(_)))
    }

    fn spend(&mut self) {
        match self.stage.take() {
            Some(Stage::Login(login)) => self.core.keystore().abandon(&login.operation_id),
            Some(Stage::Upgrade(upgrade)) => {
                let account_id = &upgrade.ready.account_id;
                self.core.keystore().credential_target_abandon(account_id);
                if upgrade.claim.held {
                    crate::keystore::lock(&self.core, account_id);
                    self.core.auth().forget(account_id);
                }
            }
            None => {}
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
    let claim = Claim::new(core, account_id);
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
                methods: two_factor.methods.clone(),
                email: credentials.email.clone(),
                expires_at: crate::deadline::after(Duration::from_secs(
                    two_factor.expires_in_seconds,
                )),
                stage: Some(Stage::Login(LoginFactor {
                    account_id: account_id.to_owned(),
                    claim,
                    operation_id: operation.keep(),
                    pending_token: Zeroizing::new(two_factor.pending_token.clone()),
                    password: credentials.password.clone(),
                    remember: credentials.remember,
                })),
            };
            if *cancel.borrow() {
                return Err(SignInError::Cancelled.into());
            }
            Ok(Outcome::TwoFactor(pending))
        }
        LoginStep::Grant(grant) => {
            finish(
                core,
                &grant,
                &operation.id,
                claim,
                &credentials.password,
                &credentials.email,
                credentials.remember,
            )
            .await
        }
    }
}

enum Factor<'a> {
    Code(CodeKind, &'a str),
    Key(&'a serde_json::Value),
}

pub async fn verify_two_factor(
    pending: &mut Pending,
    kind: CodeKind,
    code: &str,
) -> Result<Outcome, SignInError> {
    verify(pending, Factor::Code(kind, code)).await
}

pub async fn verify_two_factor_key(
    pending: &mut Pending,
    credential: &serde_json::Value,
) -> Result<Outcome, SignInError> {
    verify(pending, Factor::Key(credential)).await
}

pub async fn key_challenge(pending: &mut Pending) -> Result<serde_json::Value, SignInError> {
    if pending.is_expired() && !pending.is_upgrade() {
        pending.spend();
    }
    let core = pending.core.clone();
    match &pending.stage {
        Some(Stage::Login(login)) => {
            crate::api::twofactor::webauthn_login_init(core.api(), &login.pending_token)
                .await
                .map(|options| options.public_key)
                .map_err(|err| SignInError::from_two_factor(&err))
        }
        Some(Stage::Upgrade(upgrade)) => {
            upgrade
                .migration
                .key_challenge()
                .await
                .map_err(|err| match err {
                    CodeError::Expired => SignInError::ChallengeExpired,
                    _ => SignInError::Failed,
                })
        }
        None => Err(SignInError::ChallengeExpired),
    }
}

async fn verify(pending: &mut Pending, factor: Factor<'_>) -> Result<Outcome, SignInError> {
    if pending.is_expired() && !pending.is_upgrade() {
        pending.spend();
    }
    let core = pending.core.clone();
    match &pending.stage {
        Some(Stage::Login(login)) => {
            let grant = match factor {
                Factor::Code(kind, code) => {
                    session::verify_two_factor(
                        core.api(),
                        &login.account_id,
                        kind,
                        &login.pending_token,
                        code,
                        login.remember,
                    )
                    .await
                }
                Factor::Key(credential) => {
                    crate::api::twofactor::webauthn_login_verify(
                        core.api(),
                        Some(&login.account_id),
                        &login.pending_token,
                        credential,
                        login.remember,
                    )
                    .await
                }
            };
            settle(pending, grant).await
        }
        Some(Stage::Upgrade(upgrade)) => {
            let target = match factor {
                Factor::Code(kind, code) => upgrade.migration.confirm_code(kind, code).await,
                Factor::Key(credential) => upgrade.migration.confirm_key(credential).await,
            };
            match target {
                Err(CodeError::Rejected) => Err(SignInError::CodeRejected),
                Err(err) => {
                    tracing::warn!("signin: the second factor for the upgrade failed: {err}");
                    leave_upgrade(pending, None).await.map(Outcome::SignedIn)
                }
                Ok(target) => leave_upgrade(pending, Some(target))
                    .await
                    .map(Outcome::SignedIn),
            }
        }
        None => Err(SignInError::ChallengeExpired),
    }
}

pub async fn skip_upgrade(mut pending: Pending) -> Result<SignedIn, SignInError> {
    leave_upgrade(&mut pending, None).await
}

async fn leave_upgrade(
    pending: &mut Pending,
    target: Option<TargetProof>,
) -> Result<SignedIn, SignInError> {
    let upgrade = match pending.stage.take() {
        Some(Stage::Upgrade(upgrade)) => *upgrade,
        other => {
            pending.stage = other;
            return Err(SignInError::ChallengeExpired);
        }
    };
    let UpgradeFactor {
        claim,
        migration,
        ready,
    } = upgrade;
    match target {
        Some(target) => {
            if let Err(err) = migration.complete(target, &|_| {}).await {
                tracing::warn!("signin: the credential was not upgraded: {err}");
            }
        }
        None => migration.abandon().await,
    }
    enter(&pending.core, ready, claim)
        .await
        .map_err(Failure::settle)
}

async fn settle(
    pending: &mut Pending,
    grant: Result<SessionGrant, ApiError>,
) -> Result<Outcome, SignInError> {
    let grant = match grant.map_err(|err| SignInError::from_two_factor(&err)) {
        Ok(grant) => grant,
        Err(SignInError::CodeRejected) => return Err(SignInError::CodeRejected),
        Err(err) => {
            pending.spend();
            return Err(err);
        }
    };
    let Some(Stage::Login(login)) = pending.stage.take() else {
        return Err(SignInError::ChallengeExpired);
    };
    let core = pending.core.clone();
    let operation = Operation {
        core: &core,
        id: login.operation_id,
        held: true,
    };
    finish(
        &core,
        &grant,
        &operation.id,
        login.claim,
        &login.password,
        &pending.email,
        login.remember,
    )
    .await
    .map_err(Failure::settle)
}

async fn finish(
    core: &Arc<Core>,
    grant: &SessionGrant,
    operation_id: &str,
    claim: Claim,
    password: &Zeroizing<String>,
    email: &str,
    remember: bool,
) -> Result<Outcome, Failure> {
    let unlocked_email = unlock(core, grant, operation_id).await?;
    let ready = Ready {
        account_id: grant.account_id.clone(),
        email: if unlocked_email.is_empty() {
            email.to_owned()
        } else {
            unlocked_email
        },
        remember,
        server_half: grant.server_half.clone().map(Zeroizing::new),
    };
    if let Some(offer) = &grant.credential_migration {
        match credential_migration::at_login(core, &ready.account_id, password, offer).await {
            Ok(credential_migration::Outcome::Complete) => {}
            Ok(credential_migration::Outcome::TwoFactor(migration)) => {
                return Ok(Outcome::TwoFactor(Pending {
                    core: core.clone(),
                    methods: migration.methods().to_vec(),
                    email: email.to_owned(),
                    expires_at: migration.expires_at(),
                    stage: Some(Stage::Upgrade(Box::new(UpgradeFactor {
                        claim,
                        migration,
                        ready,
                    }))),
                }));
            }
            Err(err) => tracing::warn!("signin: the credential was not upgraded: {err}"),
        }
    }
    enter(core, ready, claim).await.map(Outcome::SignedIn)
}

async fn unlock(
    core: &Arc<Core>,
    grant: &SessionGrant,
    operation_id: &str,
) -> Result<String, Failure> {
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
            server_auth_scheme: AuthScheme::OpaqueV1,
        },
    )
    .await;
    let err = match unlocked {
        Ok(OpaqueCompleteLoginUnlockResponse::Ok { email, .. }) => return Ok(email),
        Ok(OpaqueCompleteLoginUnlockResponse::Err {
            code: "no_pending_operation",
            ..
        }) => SignInError::Interrupted,
        Ok(OpaqueCompleteLoginUnlockResponse::Err { .. }) | Err(_) => SignInError::UnlockFailed,
    };
    core.auth().forget(account_id);
    Err(err.into())
}

async fn enter(core: &Arc<Core>, ready: Ready, mut claim: Claim) -> Result<SignedIn, Failure> {
    let account_id = ready.account_id.as_str();
    if ready.remember {
        remember_session(core, account_id, ready.server_half).await;
    }
    crate::account::load_profile(core, account_id).await;
    let email = core
        .account()
        .profile(account_id)
        .data()
        .map(|me| me.email.clone())
        .filter(|e| !e.is_empty())
        .unwrap_or(ready.email);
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
    claim.settle();
    Ok(SignedIn {
        account_id: account_id.to_owned(),
        slot,
        email,
    })
}

async fn remember_session(
    core: &Arc<Core>,
    account_id: &str,
    server_half: Option<Zeroizing<String>>,
) {
    let saving = core.clone();
    let id = account_id.to_owned();
    let saved = tokio::task::spawn_blocking(move || {
        crate::keystore::enroll_persistent(
            &saving,
            EnrollPersistentArgs {
                account_id: id.clone(),
                server_half: server_half.map(|half| half.as_str().to_owned()),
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
