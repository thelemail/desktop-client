pub mod checkout;
pub mod plans;

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thelemail_keystore::{
    OpaqueFinalizeRegisterArgs, OpaqueFinishRegistrationArgs, OpaqueFinishRegistrationResponse,
    OpaqueStartRegistrationArgs,
};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::Core;
use crate::api::billing::PlanCode;
use crate::api::register::{self as api, RegisterRequest};
use crate::api::workspaces::{self, InviteRegistration};
use crate::api::{ApiError, ErrorCode};
use crate::proof::{self, ProofError};
use crate::signin::{self, Credentials, Outcome, SignedIn};

pub const MAX_HANDLE: usize = 30;
pub const MAX_NAME: usize = 120;
const MAX_SUGGESTIONS: usize = 3;
const RENEW_MARGIN: Duration = Duration::from_secs(20);
const SOURCE: &str = "desktop-register";

pub fn normalize_handle(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .take(MAX_HANDLE)
        .collect()
}

pub fn is_valid_handle(handle: &str) -> bool {
    let bytes = handle.as_bytes();
    let edge = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    let inner = |b: &u8| edge(b) || matches!(b, b'.' | b'_' | b'-');
    (3..=MAX_HANDLE).contains(&bytes.len())
        && bytes.first().is_some_and(edge)
        && bytes.last().is_some_and(edge)
        && bytes.iter().all(inner)
}

pub fn suggestions(handle: &str) -> Vec<String> {
    let base = handle.trim_end_matches(['.', '_', '-']);
    if base.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for candidate in [
        format!("{base}.mail"),
        format!("{base}mail"),
        format!("{base}.post"),
    ] {
        if candidate != handle && !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    out
}

pub fn is_valid_name(name: &str) -> bool {
    let n = name.trim().chars().count();
    (1..=MAX_NAME).contains(&n)
}

pub fn new_signup_session() -> String {
    hex::encode(rand::random::<[u8; 16]>())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandleCheck {
    Available,
    Taken(Vec<String>),
    Unknown,
}

pub async fn check_handle(core: &Arc<Core>, handle: &str, session: &str) -> HandleCheck {
    match api::address_available(core.api(), handle, Some(session)).await {
        Ok(true) => HandleCheck::Available,
        Ok(false) => {
            let candidates: Vec<String> = suggestions(handle)
                .into_iter()
                .filter(|c| is_valid_handle(c))
                .collect();
            let checks = candidates.iter().map(|c| async move {
                api::address_available(core.api(), c, Some(session))
                    .await
                    .unwrap_or(false)
            });
            let results = futures_util::future::join_all(checks).await;
            HandleCheck::Taken(
                candidates
                    .into_iter()
                    .zip(results)
                    .filter_map(|(c, ok)| ok.then_some(c))
                    .take(MAX_SUGGESTIONS)
                    .collect(),
            )
        }
        Err(_) => HandleCheck::Unknown,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegisterError {
    #[error("address taken")]
    AddressTaken,
    #[error("invite unavailable")]
    InviteUnavailable,
    #[error("busy")]
    Busy,
    #[error("proof failed")]
    ProofFailed,
    #[error("keys failed")]
    KeysFailed,
    #[error("key changes are paused")]
    Paused,
    #[error("network")]
    Network,
    #[error("refused: {0}")]
    Refused(String),
    #[error("failed")]
    Failed,
    #[error("cancelled")]
    Cancelled,
}

impl RegisterError {
    fn from_api(err: &ApiError) -> Self {
        match err.code() {
            Some(ErrorCode::AddressTaken) => return Self::AddressTaken,
            Some(ErrorCode::InviteNotAcceptable) => return Self::InviteUnavailable,
            _ => {}
        }
        match err {
            ApiError::RateLimited { .. } | ApiError::Server { status: 503, .. } => Self::Busy,
            ApiError::Network => Self::Network,
            ApiError::Validation { body, .. }
                if body
                    .as_ref()
                    .is_some_and(|b| b.code.as_str().starts_with("proof_")) =>
            {
                Self::ProofFailed
            }
            _ => err
                .body()
                .map(|b| b.message.trim())
                .filter(|m| !m.is_empty())
                .map_or(Self::Failed, |m| Self::Refused(m.to_owned())),
        }
    }
}

fn from_proof(err: ProofError) -> RegisterError {
    match err {
        ProofError::Cancelled => RegisterError::Cancelled,
        ProofError::Failed => RegisterError::ProofFailed,
    }
}

struct Solved {
    payload: Zeroizing<String>,
    expires_at: u64,
}

type Solving = JoinHandle<Result<Solved, RegisterError>>;

struct Pending {
    email: String,
    task: Solving,
    stop: watch::Sender<bool>,
}

impl Pending {
    fn cancel(self) {
        let _ = self.stop.send(true);
        self.task.abort();
    }
}

#[derive(Default)]
pub struct Proofs {
    pending: Mutex<Option<Pending>>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn solve_for(
    core: Arc<Core>,
    email: String,
    stop: watch::Receiver<bool>,
) -> Result<Solved, RegisterError> {
    let challenge = api::registration_challenge(core.api(), &email)
        .await
        .map_err(|e| RegisterError::from_api(&e))?;
    let expires_at = challenge
        .get("parameters")
        .and_then(|p| p.get("expiresAt"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let payload = proof::solve(&challenge, stop).await.map_err(from_proof)?;
    Ok(Solved {
        payload,
        expires_at,
    })
}

impl Proofs {
    fn spawn(runtime: &Handle, core: &Arc<Core>, email: &str) -> Pending {
        let (stop, rx) = watch::channel(false);
        let task = runtime.spawn(solve_for(core.clone(), email.to_owned(), rx));
        Pending {
            email: email.to_owned(),
            task,
            stop,
        }
    }

    pub fn prepare(&self, runtime: &Handle, core: &Arc<Core>, email: &str) {
        let mut pending = self.pending.lock().expect("proofs");
        if pending.as_ref().is_some_and(|p| p.email == email) {
            return;
        }
        if let Some(old) = pending.take() {
            old.cancel();
        }
        *pending = Some(Self::spawn(runtime, core, email));
    }

    pub fn clear(&self) {
        if let Some(old) = self.pending.lock().expect("proofs").take() {
            old.cancel();
        }
    }

    async fn fresh(
        core: &Arc<Core>,
        email: &str,
        cancel: &watch::Receiver<bool>,
    ) -> Result<Solved, RegisterError> {
        solve_for(core.clone(), email.to_owned(), cancel.clone()).await
    }

    async fn take(
        &self,
        core: &Arc<Core>,
        email: &str,
        cancel: &watch::Receiver<bool>,
    ) -> Result<Zeroizing<String>, RegisterError> {
        let claimed = self.pending.lock().expect("proofs").take();
        let ready = match claimed {
            Some(p) if p.email == email => claim(p, cancel).await?,
            Some(other) => {
                other.cancel();
                None
            }
            None => None,
        };
        let solved = match ready {
            Some(solved) => solved,
            None => Self::fresh(core, email, cancel).await?,
        };
        if solved.expires_at < now_secs() + RENEW_MARGIN.as_secs() {
            return Ok(Self::fresh(core, email, cancel).await?.payload);
        }
        Ok(solved.payload)
    }
}

async fn claim(
    pending: Pending,
    cancel: &watch::Receiver<bool>,
) -> Result<Option<Solved>, RegisterError> {
    let Pending { task, stop, .. } = pending;
    let mut cancel = cancel.clone();
    let mut task = task;
    tokio::select! {
        done = &mut task => Ok(match done {
            Ok(Ok(solved)) => Some(solved),
            _ => None,
        }),
        Ok(()) = async { cancel.wait_for(|c| *c).await.map(drop) } => {
            let _ = stop.send(true);
            task.abort();
            Err(RegisterError::Cancelled)
        }
    }
}

impl Drop for Proofs {
    fn drop(&mut self) {
        self.clear();
    }
}

pub struct NewAccount {
    pub email: String,
    pub full_name: String,
    pub password: Zeroizing<String>,
    pub plan: Option<PlanCode>,
    pub remember: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Keys,
    Account,
    Opening,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via<'a> {
    Signup { session: &'a str },
    Invite { token: &'a str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Created {
    SignedIn(SignedIn),
    SignIn,
}

struct Operation<'a> {
    core: &'a Core,
    id: String,
    held: bool,
}

impl Drop for Operation<'_> {
    fn drop(&mut self) {
        if self.held {
            self.core.keystore().abandon(&self.id);
        }
    }
}

fn check(cancel: &watch::Receiver<bool>) -> Result<(), RegisterError> {
    if *cancel.borrow() {
        Err(RegisterError::Cancelled)
    } else {
        Ok(())
    }
}

fn retryable(err: &ApiError) -> bool {
    err.status() == Some(422)
        && matches!(
            err.code(),
            Some(ErrorCode::ProofInvalid | ErrorCode::ProofExpired | ErrorCode::ProofReused)
        )
}

async fn init(
    core: &Arc<Core>,
    proofs: &Proofs,
    email: &str,
    request: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<api::RegistrationInit, RegisterError> {
    let payload = proofs.take(core, email, cancel).await?;
    check(cancel)?;
    match api::registration_init(core.api(), email, request, Some(&payload)).await {
        Err(err) if retryable(&err) => {
            let payload = proofs.take(core, email, cancel).await?;
            check(cancel)?;
            api::registration_init(core.api(), email, request, Some(&payload))
                .await
                .map_err(|e| RegisterError::from_api(&e))
        }
        other => other.map_err(|e| RegisterError::from_api(&e)),
    }
}

pub async fn create(
    core: &Arc<Core>,
    proofs: &Proofs,
    account: &NewAccount,
    via: Via<'_>,
    cancel: watch::Receiver<bool>,
    stage: &(dyn Fn(Stage) + Send + Sync),
) -> Result<Created, RegisterError> {
    stage(Stage::Keys);
    check(&cancel)?;
    crate::policy::allow_key_change(core)
        .await
        .map_err(|_| RegisterError::Paused)?;
    let start = core
        .keystore()
        .opaque_start_registration(OpaqueStartRegistrationArgs {
            email: account.email.clone(),
            password: account.password.as_str().to_owned(),
        })
        .await
        .map_err(|_| RegisterError::KeysFailed)?;
    let mut operation = Operation {
        core,
        id: start.operation_id,
        held: true,
    };
    let granted = init(
        core,
        proofs,
        &account.email,
        &start.registration_request,
        &cancel,
    )
    .await?;
    check(&cancel)?;
    let finished = crate::keystore::opaque_finish_registration(
        core,
        OpaqueFinishRegistrationArgs {
            operation_id: operation.id.clone(),
            account_id: granted.account_id.clone(),
            registration_response: granted.registration_response.clone(),
        },
    )
    .await;
    let OpaqueFinishRegistrationResponse::Ok {
        opaque_record,
        wrapped_master_key,
        master_key_id,
        opaque_params_version,
        public_key,
        encrypted_private_key,
        ..
    } = finished
    else {
        return Err(RegisterError::KeysFailed);
    };
    stage(Stage::Account);
    check(&cancel)?;
    let full_name = account.full_name.trim();
    let created = match via {
        Via::Signup { session } => {
            api::register(
                core.api(),
                &RegisterRequest {
                    email: &account.email,
                    full_name,
                    registration_id: &granted.registration_id,
                    opaque_record: &opaque_record,
                    wrapped_master_key: &wrapped_master_key,
                    master_key_id: &master_key_id,
                    opaque_params_version,
                    public_key: &public_key,
                    encrypted_private_key: &encrypted_private_key,
                    plan: account.plan.as_ref(),
                    source: SOURCE,
                },
                session,
            )
            .await
        }
        Via::Invite { token } => {
            workspaces::register_from_invite(
                core.api(),
                &InviteRegistration {
                    token,
                    email: &account.email,
                    full_name,
                    registration_id: &granted.registration_id,
                    opaque_record: &opaque_record,
                    wrapped_master_key: &wrapped_master_key,
                    master_key_id: &master_key_id,
                    opaque_params_version,
                    public_key: &public_key,
                    encrypted_private_key: &encrypted_private_key,
                },
            )
            .await
        }
    };
    created.map_err(|e| RegisterError::from_api(&e))?;
    operation.held = false;
    core.keystore()
        .opaque_finalize_register(OpaqueFinalizeRegisterArgs {
            operation_id: operation.id.clone(),
            account_id: granted.account_id,
        });
    stage(Stage::Opening);
    let credentials = Credentials {
        email: account.email.clone(),
        password: account.password.clone(),
        remember: account.remember,
    };
    match signin::sign_in(core, &credentials, None, cancel, &|_| {}).await {
        Ok(Outcome::SignedIn(signed)) => Ok(Created::SignedIn(signed)),
        Err(signin::SignInError::Cancelled) => Err(RegisterError::Cancelled),
        _ => Ok(Created::SignIn),
    }
}

#[cfg(test)]
mod tests;
