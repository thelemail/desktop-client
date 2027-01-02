use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use thelemail_keystore::{
    CredentialCheck, CredentialError, HeadInputs, LoadAccountKeysArgs, OpaqueFinishAuthArgs,
    OpaqueFinishAuthResponse, OpaqueSecret, OpaqueStartAuthArgs,
};
use zeroize::Zeroizing;

use crate::Core;
use crate::api::credential_migrations::{
    self as api, AccountState, Migration, MigrationKind, MigrationOffer, MigrationState, Started,
    TargetLogin, TargetProof,
};
use crate::api::session::{CodeKind, TwoFactorMethod, TwoFactorPending};
use crate::api::{ApiError, ErrorCode, twofactor};
use crate::productkeys::{self, Blocked};
use crate::recovery::offline;
use crate::successor::{self, HeadError, lost_response};

pub mod passkey;

const RESEND_ATTEMPTS: u32 = 3;
const RESEND_DELAY: Duration = Duration::from_millis(400);
const POLL: Duration = Duration::from_secs(1);
const POLL_FAILURES: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Staging,
    Proving,
    Activating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChangeError {
    #[error(transparent)]
    Head(#[from] Blocked),
    #[error("vault locked")]
    Locked,
    #[error("confirmation needed")]
    ConfirmNeeded,
    #[error("change request expired")]
    Expired,
    #[error("new credential rejected")]
    Rejected,
    #[error("rate limited")]
    RateLimited,
    #[error("server refused")]
    Server,
    #[error("activation was not confirmed")]
    Unconfirmed,
}

impl ChangeError {
    pub fn retryable(self) -> bool {
        matches!(self, Self::Head(_) | Self::RateLimited | Self::Server)
    }
}

impl From<ApiError> for ChangeError {
    fn from(err: ApiError) -> Self {
        match err {
            ApiError::Unauthorized(_)
            | ApiError::Forbidden(_)
            | ApiError::Conflict(_)
            | ApiError::SessionLost => Self::Expired,
            ApiError::Validation { status: 422, .. } => Self::Rejected,
            ApiError::RateLimited { .. } => Self::RateLimited,
            _ => Self::Server,
        }
    }
}

impl From<CredentialError> for ChangeError {
    fn from(err: CredentialError) -> Self {
        match err {
            CredentialError::Locked => Self::Locked,
            CredentialError::Refused(reason) => {
                tracing::warn!("credential migration: refused: {reason}");
                Self::Rejected
            }
        }
    }
}

impl From<HeadError> for ChangeError {
    fn from(err: HeadError) -> Self {
        tracing::warn!("credential migration: account head: {err}");
        match err {
            HeadError::Api(err) => err.into(),
            HeadError::Keystore(err) => err.into(),
            HeadError::Malformed(_) => Self::Rejected,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("code not accepted")]
    Rejected,
    #[error("rate limited")]
    Locked,
    #[error("challenge expired")]
    Expired,
    #[error("unexpected response")]
    Unexpected,
    #[error("network")]
    Network,
}

fn code_error(err: &ApiError) -> CodeError {
    match err {
        ApiError::Unauthorized(_) | ApiError::Validation { .. } => CodeError::Rejected,
        ApiError::NotFound(_) | ApiError::Status { status: 410, .. } => CodeError::Expired,
        ApiError::RateLimited { .. } => CodeError::Locked,
        _ => CodeError::Network,
    }
}

#[derive(Default)]
pub struct Journal {
    open: Mutex<HashMap<String, String>>,
    turn: tokio::sync::Mutex<()>,
}

impl Journal {
    fn write(&self, account_id: &str, migration_id: &str) {
        self.open
            .lock()
            .expect("migration journal")
            .insert(account_id.to_owned(), migration_id.to_owned());
    }

    pub(crate) fn read(&self, account_id: &str) -> Option<String> {
        self.open
            .lock()
            .expect("migration journal")
            .get(account_id)
            .cloned()
    }

    fn clear(&self, account_id: &str, migration_id: &str) {
        let mut open = self.open.lock().expect("migration journal");
        if open.get(account_id).is_some_and(|id| id == migration_id) {
            open.remove(account_id);
        }
    }
}

#[derive(Clone, Copy)]
enum Secret<'a> {
    Password(&'a Zeroizing<String>),
    Phrase(&'a Zeroizing<String>),
}

impl<'a> Secret<'a> {
    fn value(self) -> &'a str {
        match self {
            Self::Password(value) | Self::Phrase(value) => value,
        }
    }

    fn is_phrase(self) -> bool {
        matches!(self, Self::Phrase(_))
    }

    fn opaque(self) -> OpaqueSecret<'a> {
        match self {
            Self::Password(value) => OpaqueSecret::Password(value),
            Self::Phrase(value) => OpaqueSecret::Phrase(value),
        }
    }
}

struct Run {
    core: Arc<Core>,
    account_id: String,
    migration_id: String,
    reset: bool,
    account: Option<AccountState>,
    source: Value,
    head_mark: Option<Value>,
    grant: Zeroizing<String>,
    background: bool,
}

struct Login {
    core: Arc<Core>,
    id: String,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.core.keystore().abandon(&self.id);
    }
}

pub struct Pending {
    run: Run,
    login: Login,
    token: Zeroizing<String>,
    methods: Vec<TwoFactorMethod>,
    expires_at: Instant,
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending")
            .field("methods", &self.methods)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum Outcome {
    Complete,
    TwoFactor(Box<Pending>),
}

async fn resend<T, F>(call: impl Fn() -> F) -> Result<T, ApiError>
where
    F: Future<Output = Result<T, ApiError>>,
{
    let mut attempt = 1;
    loop {
        match call().await {
            Err(err) if lost_response(&err) && attempt < RESEND_ATTEMPTS => {
                tokio::time::sleep(RESEND_DELAY * attempt).await;
                attempt += 1;
            }
            other => return other,
        }
    }
}

async fn until_closed<F>(first: Migration, read: impl Fn() -> F) -> Result<Migration, ChangeError>
where
    F: Future<Output = Result<Migration, ApiError>>,
{
    let mut current = first;
    let mut failures = 0;
    while current.state == MigrationState::Activating {
        tokio::time::sleep(POLL).await;
        match read().await {
            Ok(next) => {
                current = next;
                failures = 0;
            }
            Err(err) if lost_response(&err) || matches!(err, ApiError::RateLimited { .. }) => {
                failures += 1;
                if failures >= POLL_FAILURES {
                    return Err(ChangeError::Unconfirmed);
                }
            }
            Err(err) => {
                tracing::warn!("credential migration: activation status refused: {err}");
                return Err(ChangeError::Unconfirmed);
            }
        }
    }
    Ok(current)
}

async fn drop_migration(core: &Core, account_id: &str, migration_id: &str) {
    core.keystore().credential_target_abandon(account_id);
    if let Err(err) = api::cancel(core.api(), account_id, migration_id).await {
        tracing::warn!("credential migration: cancel failed: {err}");
    }
    core.credentials().clear(account_id, migration_id);
}

impl Run {
    fn new(
        core: &Arc<Core>,
        account_id: &str,
        source: Value,
        grant: Zeroizing<String>,
        background: bool,
    ) -> Result<Self, ChangeError> {
        let migration_id = source
            .get("migrationId")
            .and_then(Value::as_str)
            .ok_or(ChangeError::Server)?
            .to_owned();
        let run = Self {
            core: core.clone(),
            account_id: account_id.to_owned(),
            migration_id,
            grant,
            reset: source["kind"] == MigrationKind::RecoveryReset.as_str(),
            account: None,
            head_mark: None,
            background,
            source,
        };
        if !run.reset {
            core.credentials().write(account_id, &run.migration_id);
        }
        Ok(run)
    }

    async fn guarded<T>(
        &self,
        work: impl Future<Output = Result<T, ChangeError>>,
    ) -> Result<T, ChangeError> {
        let result = work.await;
        if let Err(err) = &result
            && *err != ChangeError::Unconfirmed
        {
            self.discard().await;
        }
        result
    }

    async fn discard(&self) {
        if self.reset {
            self.core
                .keystore()
                .credential_target_abandon(&self.account_id);
        } else {
            drop_migration(&self.core, &self.account_id, &self.migration_id).await;
        }
    }

    async fn head_inputs(&mut self, required: bool) -> Result<Option<HeadInputs>, ChangeError> {
        if !self.reset {
            return match required {
                true => Ok(Some(successor::inputs(&self.core, &self.account_id).await?)),
                false => Ok(None),
            };
        }
        let mut account =
            resend(|| api::account_state(self.core.api(), &self.migration_id, &self.grant)).await?;
        let keys = std::mem::take(&mut account.keys);
        let account = self.account.insert(account);
        let keys = LoadAccountKeysArgs::from_list(&self.account_id, keys);
        if !self.core.keystore().recovered_keys_open(&keys) {
            tracing::warn!("credential migration: the head follows at sign-in");
            return Ok(None);
        }
        Ok(successor::reset_inputs(
            &self.core,
            &self.account_id,
            account,
        )?)
    }

    async fn staged_bundles(&self, head: Option<&str>) -> Result<Vec<Value>, ChangeError> {
        Ok(match (head, &self.account) {
            (None, _) => Vec::new(),
            (Some(head), Some(account)) => successor::reset_bundles(account, head)?,
            (Some(head), None) => {
                successor::committed_bundles(&self.core, &self.account_id, head).await?
            }
        })
    }

    async fn stage(&mut self, secret: Secret<'_>, head_required: bool) -> Result<(), ChangeError> {
        let core = self.core.clone();
        let keystore = core.keystore();
        let target = keystore.credential_target_start(&self.account_id, secret.opaque())?;
        let _registration = Login {
            core: self.core.clone(),
            id: target.operation_id.clone(),
        };
        let response = resend(|| {
            api::register(
                self.core.api(),
                &self.migration_id,
                &self.grant,
                &target.registration_request,
            )
        })
        .await?;
        let head = self.head_inputs(head_required).await?;
        let out = keystore
            .credential_target_stage(&self.account_id, &target, &response, &self.source, head)
            .await?;
        self.head_mark = out.head_mark;
        resend(|| {
            api::stage(
                self.core.api(),
                &self.migration_id,
                &self.grant,
                &out.staged,
            )
        })
        .await?;
        Ok(())
    }

    async fn target_login(&self, secret: Secret<'_>) -> Result<(Login, TargetLogin), ChangeError> {
        let keystore = self.core.keystore();
        let start = keystore
            .opaque_start_auth(OpaqueStartAuthArgs {
                password: secret.value().to_owned(),
                email: None,
                recovery: secret.is_phrase(),
            })
            .await
            .map_err(|_| ChangeError::Locked)?;
        let login = Login {
            core: self.core.clone(),
            id: start.operation_id,
        };
        let init =
            api::target_init(self.core.api(), &self.migration_id, &self.grant, &start.ke1).await?;
        let finished = keystore
            .opaque_finish_auth(OpaqueFinishAuthArgs {
                operation_id: login.id.clone(),
                account_id: self.account_id.clone(),
                ke2: init.ke2,
                recovery: secret.is_phrase(),
            })
            .await;
        let OpaqueFinishAuthResponse::Ok { ke3, .. } = finished else {
            return Err(ChangeError::Rejected);
        };
        let ke3 = Zeroizing::new(ke3);
        let answer = api::target_complete(
            self.core.api(),
            &self.migration_id,
            &self.grant,
            &init.challenge_id,
            &ke3,
        )
        .await?;
        Ok((login, answer))
    }

    async fn prove(
        self,
        login: Login,
        target: TargetProof,
        progress: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), ChangeError> {
        self.guarded(async {
            if target.migration_id != self.migration_id {
                return Err(ChangeError::Rejected);
            }
            progress(Step::Proving);
            let staged =
                resend(|| api::staged_state(self.core.api(), &self.migration_id, &target.grant))
                    .await?;
            let bundles = self.staged_bundles(staged.head.as_deref()).await?;
            let proved = self
                .core
                .keystore()
                .credential_target_verify(
                    &self.account_id,
                    &self.source,
                    CredentialCheck {
                        operation_id: &login.id,
                        staged: &staged,
                        secret_bundles: bundles,
                        challenge: &target.challenge,
                        clock_offset_ms: self.core.net().clock_offset_ms(),
                    },
                )
                .await?;
            resend(|| api::prove(self.core.api(), &self.migration_id, &target.grant, &proved))
                .await?;
            progress(Step::Activating);
            Ok(())
        })
        .await?;
        drop(login);
        self.activate().await
    }

    async fn activated(&self) -> Result<Migration, ChangeError> {
        match resend(|| api::activate(self.core.api(), &self.migration_id, &self.grant)).await {
            Ok(first) => Ok(first),
            Err(err) if lost_response(&err) => Err(ChangeError::Unconfirmed),
            Err(err) => self.guarded(async { Err(err.into()) }).await,
        }
    }

    async fn settle(&self) -> Result<(), ChangeError> {
        let first = self.activated().await?;
        self.close(first).await
    }

    async fn activate(self) -> Result<(), ChangeError> {
        let first = self.activated().await?;
        if self.background && first.state == MigrationState::Activating {
            tokio::spawn(async move {
                if let Err(err) = self.close(first).await {
                    tracing::warn!("credential migration: activation did not settle: {err}");
                }
            });
            return Ok(());
        }
        self.close(first).await
    }

    async fn close(&self, first: Migration) -> Result<(), ChangeError> {
        let closed = until_closed(first, || {
            api::activate(self.core.api(), &self.migration_id, &self.grant)
        })
        .await?;
        if closed.state == MigrationState::Active {
            self.commit();
            return Ok(());
        }
        tracing::warn!(
            "credential migration: ended as {} ({:?})",
            closed.state.as_str(),
            closed.close_reason
        );
        self.guarded(async { Err(ChangeError::Expired) }).await
    }

    fn commit(&self) {
        let keeps_secret = self.source["kind"] == MigrationKind::PasskeyRemove.as_str();
        if !keeps_secret
            && let Err(err) = self
                .core
                .keystore()
                .credential_target_commit(&self.account_id, &self.source)
        {
            tracing::warn!("credential migration: the new credential was not taken: {err}");
            crate::keystore::forget_persisted(&self.core, &self.account_id);
        }
        successor::remember(&self.core, &self.account_id, self.head_mark.as_ref());
        self.core
            .credentials()
            .clear(&self.account_id, &self.migration_id);
    }
}

async fn migrate(
    core: &Arc<Core>,
    account_id: &str,
    secret: Secret<'_>,
    started: Started,
    background: bool,
    progress: &(dyn Fn(Step) + Send + Sync),
) -> Result<Outcome, ChangeError> {
    let grant = Zeroizing::new(started.migration_grant.clone());
    let mut run = Run::new(core, account_id, started.source(), grant, background)?;
    let staged = run.stage(secret, started.head_required).await;
    run.guarded(async { staged }).await?;
    let (login, answer) = run.guarded(run.target_login(secret)).await?;
    match (answer.two_factor, answer.target_proof) {
        (Some(two_factor), _) => Ok(Outcome::TwoFactor(Box::new(Pending::new(
            run,
            login,
            &two_factor,
        )))),
        (None, Some(target)) => {
            run.prove(login, target, progress).await?;
            Ok(Outcome::Complete)
        }
        (None, None) => run.guarded(async { Err(ChangeError::Server) }).await,
    }
}

pub async fn change_password(
    core: &Arc<Core>,
    account_id: &str,
    new_password: &Zeroizing<String>,
    progress: &(dyn Fn(Step) + Send + Sync),
) -> Result<Outcome, ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    progress(Step::Staging);
    productkeys::require_confirmed(core, account_id).await?;
    let published = successor::ensure_current(core, account_id).await?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started = resend(|| api::start(core.api(), account_id, &operation_id)).await?;
    let outcome = migrate(
        core,
        account_id,
        Secret::Password(new_password),
        started,
        false,
        progress,
    )
    .await;
    if published {
        offline::refresh_later(core, account_id);
    }
    outcome
}

pub(crate) async fn at_login(
    core: &Arc<Core>,
    account_id: &str,
    password: &Zeroizing<String>,
    offer: &MigrationOffer,
) -> Result<Outcome, ChangeError> {
    if offer.kind != MigrationKind::Reregister {
        return Err(ChangeError::Rejected);
    }
    let _turn = core.credentials().turn.lock().await;
    productkeys::require_confirmed(core, account_id).await?;
    let published = successor::ensure_current(core, account_id).await?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started = resend(|| api::start_from_login(core.api(), offer, &operation_id)).await?;
    let outcome = migrate(
        core,
        account_id,
        Secret::Password(password),
        started,
        true,
        &|_| {},
    )
    .await;
    if published {
        offline::refresh_later(core, account_id);
    }
    outcome
}

async fn without_factor(outcome: Outcome) -> Result<(), ChangeError> {
    match outcome {
        Outcome::Complete => Ok(()),
        Outcome::TwoFactor(pending) => {
            pending.abandon().await;
            Err(ChangeError::Rejected)
        }
    }
}

pub(crate) async fn ensure_head(core: &Arc<Core>, account_id: &str) -> Result<bool, ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    productkeys::require_confirmed(core, account_id).await?;
    Ok(successor::ensure_head(core, account_id).await?)
}

pub(crate) async fn enroll_recovery(
    core: &Arc<Core>,
    account_id: &str,
    kit_id: &str,
    phrase: &Zeroizing<String>,
) -> Result<(), ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    productkeys::require_confirmed(core, account_id).await?;
    successor::ensure_current(core, account_id).await?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started =
        resend(|| api::start_recovery_enrolment(core.api(), account_id, &operation_id, kit_id))
            .await
            .map_err(|err| match err.code() {
                Some(ErrorCode::ReauthenticationRequired | ErrorCode::StepUpRequired) => {
                    ChangeError::ConfirmNeeded
                }
                _ => err.into(),
            })?;
    let secret = Secret::Phrase(phrase);
    without_factor(migrate(core, account_id, secret, started, false, &|_| {}).await?).await
}

pub(crate) async fn reset_by_recovery(
    core: &Arc<Core>,
    account_id: &str,
    reset_token: &str,
    new_password: &Zeroizing<String>,
    progress: &(dyn Fn(Step) + Send + Sync),
) -> Result<(), ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    progress(Step::Staging);
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started =
        resend(|| api::start_from_recovery(core.api(), reset_token, &operation_id)).await?;
    let secret = Secret::Password(new_password);
    without_factor(migrate(core, account_id, secret, started, false, progress).await?).await?;
    core.passkeys().forget(account_id);
    Ok(())
}

pub async fn resume(core: &Arc<Core>, account_id: &str) -> Result<Option<MigrationKind>, ApiError> {
    let _turn = core.credentials().turn.lock().await;
    let Some(migration_id) = core.credentials().read(account_id) else {
        return Ok(None);
    };
    let read = || api::status(core.api(), account_id, &migration_id);
    let current = match resend(read).await {
        Ok(current) => current,
        Err(ApiError::NotFound(_)) => {
            core.credentials().clear(account_id, &migration_id);
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    let closed = until_closed(current, read)
        .await
        .map_err(|_| ApiError::Network)?;
    if closed.state != MigrationState::Active {
        drop_migration(core, account_id, &migration_id).await;
        return Ok(None);
    }
    core.credentials().clear(account_id, &migration_id);
    Ok(Some(closed.kind))
}

impl Pending {
    fn new(run: Run, login: Login, two_factor: &TwoFactorPending) -> Self {
        Self {
            run,
            login,
            token: Zeroizing::new(two_factor.pending_token.clone()),
            methods: two_factor.methods.clone(),
            expires_at: crate::deadline::after(Duration::from_secs(two_factor.expires_in_seconds)),
        }
    }

    pub fn methods(&self) -> &[TwoFactorMethod] {
        &self.methods
    }

    pub fn expires_at(&self) -> Instant {
        self.expires_at
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    fn target(answer: Result<TargetLogin, ApiError>) -> Result<TargetProof, CodeError> {
        answer
            .map_err(|err| code_error(&err))?
            .target_proof
            .ok_or(CodeError::Unexpected)
    }

    pub async fn confirm_code(&self, kind: CodeKind, code: &str) -> Result<TargetProof, CodeError> {
        if self.is_expired() {
            return Err(CodeError::Expired);
        }
        Self::target(api::target_verify_code(self.run.core.api(), kind, &self.token, code).await)
    }

    pub async fn key_challenge(&self) -> Result<Value, CodeError> {
        if self.is_expired() {
            return Err(CodeError::Expired);
        }
        twofactor::webauthn_login_init(self.run.core.api(), &self.token)
            .await
            .map(|options| options.public_key)
            .map_err(|err| code_error(&err))
    }

    pub async fn confirm_key(&self, credential: &Value) -> Result<TargetProof, CodeError> {
        if self.is_expired() {
            return Err(CodeError::Expired);
        }
        Self::target(
            twofactor::webauthn_login_verify(
                self.run.core.api(),
                None,
                &self.token,
                credential,
                false,
            )
            .await,
        )
    }

    pub async fn complete(
        self,
        target: TargetProof,
        progress: &(dyn Fn(Step) + Send + Sync),
    ) -> Result<(), ChangeError> {
        let core = self.run.core.clone();
        let _turn = core.credentials().turn.lock().await;
        self.run.prove(self.login, target, progress).await
    }

    pub async fn abandon(self) {
        let Self { run, login, .. } = self;
        drop(login);
        run.discard().await;
    }
}

#[cfg(test)]
mod tests;
