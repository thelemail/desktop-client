use std::sync::Arc;
use std::time::{Duration, Instant};

use thelemail_keystore::{
    AuthScheme, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse, OpaquePasswordChangeCommitArgs,
    OpaquePasswordChangeCommitResponse, OpaquePasswordChangeFinishArgs,
    OpaquePasswordChangeStartArgs, OpaqueStartAuthArgs, OperationStartResponse, RewrapResponse,
};
use zeroize::Zeroizing;

use crate::Core;
use crate::api::ApiError;
use crate::api::password::{self, Complete};
use crate::api::session::{CodeKind, Rotated, TwoFactorMethod, TwoFactorPending};
use crate::api::twofactor::{self, EnrollAction, Proof};
use crate::productkeys::{self, Blocked};
use crate::signin::StepUpError;

const CHANGE_TOKEN_DEFAULT: u64 = 600;
const CHANGE_TOKEN_MARGIN: Duration = Duration::from_secs(10);

struct Held<'a> {
    core: &'a Core,
    id: String,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.core.keystore().abandon(&self.id);
    }
}

pub fn adopt(core: &Core, account_id: &str, rotated: &Rotated) -> bool {
    if rotated.account_id != account_id || rotated.access_token.is_empty() {
        return false;
    }
    core.auth().adopt_typed(
        account_id,
        &rotated.access_token,
        rotated.token_type,
        Duration::from_secs(rotated.expires_in_seconds),
        rotated.csrf_token.as_deref(),
    );
    crate::session::sync_persisted(core.net(), account_id);
    true
}

fn is_opaque(core: &Core, account_id: &str) -> bool {
    crate::keystore::status(core)
        .accounts
        .iter()
        .any(|a| a.account_id == account_id && a.auth_scheme == AuthScheme::OpaqueV1)
}

fn step_up_error(err: &ApiError, with_code: bool) -> StepUpError {
    match err {
        ApiError::Conflict(_) => StepUpError::Upgrade,
        ApiError::Unauthorized(_) if with_code => StepUpError::NotVerified,
        ApiError::Unauthorized(_) => StepUpError::Password,
        ApiError::RateLimited { .. } => StepUpError::Locked,
        _ => StepUpError::Network,
    }
}

pub async fn enroll_grant(
    core: &Arc<Core>,
    account_id: &str,
    password: &Zeroizing<String>,
    action: EnrollAction,
    proof: Option<Proof>,
) -> Result<Zeroizing<String>, StepUpError> {
    if !is_opaque(core, account_id) {
        return Err(StepUpError::Upgrade);
    }
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: password.as_str().to_owned(),
            email: None,
            recovery: false,
        })
        .await
        .map_err(|_| StepUpError::Network)?;
    let held = Held {
        core,
        id: start.operation_id,
    };
    let init = twofactor::enroll_init(core.api(), account_id, action, &start.ke1)
        .await
        .map_err(|err| step_up_error(&err, false))?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: held.id.clone(),
            account_id: account_id.to_owned(),
            ke2: init.ke2.clone(),
            recovery: false,
        })
        .await;
    let OpaqueFinishAuthResponse::Ok { ke3, .. } = finished else {
        return Err(StepUpError::Password);
    };
    let ke3 = Zeroizing::new(ke3);
    let grant = twofactor::enroll_confirm(
        core.api(),
        account_id,
        action,
        &init.challenge_id,
        &ke3,
        proof.as_ref(),
    )
    .await
    .map_err(|err| step_up_error(&err, proof.is_some()))?;
    Ok(Zeroizing::new(grant.grant.clone()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error("sign-in upgrade needed")]
    Upgrade,
    #[error("wrong password")]
    Password,
    #[error("rate limited")]
    Locked,
    #[error("network")]
    Network,
}

pub struct ChangeToken {
    token: Zeroizing<String>,
    expires: Instant,
}

impl ChangeToken {
    fn new(token: &str, expires_in: Option<u64>) -> Self {
        let ttl = Duration::from_secs(expires_in.unwrap_or(CHANGE_TOKEN_DEFAULT));
        Self {
            token: Zeroizing::new(token.to_owned()),
            expires: crate::deadline::after(ttl.saturating_sub(CHANGE_TOKEN_MARGIN)),
        }
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.expires
    }
}

pub enum Verified {
    Token(ChangeToken),
    TwoFactor {
        pending: Zeroizing<String>,
        methods: Vec<TwoFactorMethod>,
    },
}

fn verify_error(err: &ApiError) -> VerifyError {
    match err {
        ApiError::Conflict(_) => VerifyError::Upgrade,
        ApiError::Unauthorized(_) => VerifyError::Password,
        ApiError::RateLimited { .. } => VerifyError::Locked,
        _ => VerifyError::Network,
    }
}

pub async fn verify_password(
    core: &Arc<Core>,
    account_id: &str,
    current: &Zeroizing<String>,
) -> Result<Verified, VerifyError> {
    if !is_opaque(core, account_id) {
        return Err(VerifyError::Upgrade);
    }
    let start = core
        .keystore()
        .opaque_start_auth(OpaqueStartAuthArgs {
            password: current.as_str().to_owned(),
            email: None,
            recovery: false,
        })
        .await
        .map_err(|_| VerifyError::Network)?;
    let held = Held {
        core,
        id: start.operation_id,
    };
    let init = password::init(core.api(), account_id, &start.ke1)
        .await
        .map_err(|err| verify_error(&err))?;
    let finished = core
        .keystore()
        .opaque_finish_auth(OpaqueFinishAuthArgs {
            operation_id: held.id.clone(),
            account_id: account_id.to_owned(),
            ke2: init.ke2.clone(),
            recovery: false,
        })
        .await;
    let OpaqueFinishAuthResponse::Ok { ke3, .. } = finished else {
        return Err(VerifyError::Password);
    };
    let ke3 = Zeroizing::new(ke3);
    let verified = password::verify(core.api(), account_id, &init.challenge_id, &ke3)
        .await
        .map_err(|err| verify_error(&err))?;
    drop(held);
    match (&verified.change_token, &verified.two_factor) {
        (_, Some(pending)) => Ok(two_factor(pending)),
        (Some(token), None) => Ok(Verified::Token(ChangeToken::new(
            token,
            verified.change_token_expires_in_seconds,
        ))),
        (None, None) => Err(VerifyError::Network),
    }
}

fn two_factor(pending: &TwoFactorPending) -> Verified {
    Verified::TwoFactor {
        pending: Zeroizing::new(pending.pending_token.clone()),
        methods: pending.methods.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error("code not accepted")]
    Rejected,
    #[error("rate limited")]
    Locked,
    #[error("unexpected response")]
    Unexpected,
    #[error("network")]
    Network,
}

pub async fn password_second_factor(
    core: &Arc<Core>,
    kind: CodeKind,
    pending: &str,
    code: &str,
) -> Result<ChangeToken, CodeError> {
    change_token(password::verify_code(core.api(), kind, pending, code).await)
}

pub async fn password_key_challenge(
    core: &Arc<Core>,
    pending: &str,
) -> Result<serde_json::Value, CodeError> {
    twofactor::webauthn_login_init(core.api(), pending)
        .await
        .map(|options| options.public_key)
        .map_err(|err| code_error(&err))
}

pub async fn password_second_factor_key(
    core: &Arc<Core>,
    pending: &str,
    credential: &serde_json::Value,
) -> Result<ChangeToken, CodeError> {
    change_token(
        twofactor::webauthn_login_verify(core.api(), None, pending, credential, false).await,
    )
}

fn code_error(err: &ApiError) -> CodeError {
    match err {
        ApiError::Unauthorized(_) | ApiError::Validation { .. } => CodeError::Rejected,
        ApiError::RateLimited { .. } => CodeError::Locked,
        _ => CodeError::Network,
    }
}

fn change_token(
    response: Result<password::SecondFactor, ApiError>,
) -> Result<ChangeToken, CodeError> {
    let response = response.map_err(|err| code_error(&err))?;
    match (&response.change_token, response.scope.as_str()) {
        (Some(token), "password_change") => Ok(ChangeToken::new(
            token,
            response.change_token_expires_in_seconds,
        )),
        _ => Err(CodeError::Unexpected),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChangeError {
    #[error(transparent)]
    Head(#[from] Blocked),
    #[error("vault locked")]
    Locked,
    #[error("change token expired")]
    Expired,
    #[error("new key rejected")]
    Rejected,
    #[error("rate limited")]
    RateLimited,
    #[error("server refused")]
    Server,
    #[error("connection dropped after sending")]
    Unconfirmed,
}

impl ChangeError {
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::Head(_) | Self::RateLimited | Self::Server | Self::Unconfirmed
        )
    }
}

pub fn change_error(err: &ApiError) -> ChangeError {
    match err {
        ApiError::Unauthorized(_) => ChangeError::Expired,
        ApiError::Validation { status: 422, .. } => ChangeError::Rejected,
        ApiError::RateLimited { .. } => ChangeError::RateLimited,
        ApiError::Network => ChangeError::Unconfirmed,
        _ => ChangeError::Server,
    }
}

pub async fn change_password(
    core: &Arc<Core>,
    account_id: &str,
    token: &ChangeToken,
    new_password: &Zeroizing<String>,
    progress: impl Fn(usize) + Send + Sync,
) -> Result<(), ChangeError> {
    if token.expired() {
        return Err(ChangeError::Expired);
    }
    productkeys::require_confirmed(core, account_id).await?;
    let started = core
        .keystore()
        .opaque_password_change_start(OpaquePasswordChangeStartArgs {
            account_id: account_id.to_owned(),
            new_password: new_password.as_str().to_owned(),
        })
        .await;
    let OperationStartResponse::Ok {
        operation_id,
        registration_request,
        ..
    } = started
    else {
        return Err(ChangeError::Locked);
    };
    progress(2);
    let abandon = || core.keystore().abandon_password_change();
    let response =
        match password::registration_init(core.api(), account_id, &registration_request).await {
            Ok(response) => response,
            Err(err) => {
                abandon();
                return Err(match change_error(&err) {
                    ChangeError::Unconfirmed => ChangeError::Server,
                    other => other,
                });
            }
        };
    let rewrapped = core
        .keystore()
        .opaque_password_change_finish(OpaquePasswordChangeFinishArgs {
            account_id: account_id.to_owned(),
            operation_id: operation_id.clone(),
            registration_response: response,
        })
        .await;
    let RewrapResponse::Ok {
        opaque_record,
        wrapped_master_key,
        master_key_id,
        opaque_params_version,
        ..
    } = rewrapped
    else {
        abandon();
        return Err(ChangeError::Expired);
    };
    let body = Complete {
        change_token: token.token.as_str().to_owned(),
        opaque_record,
        wrapped_master_key,
        master_key_id,
        opaque_params_version: i64::from(opaque_params_version),
    };
    if let Err(err) = password::complete(core.api(), account_id, &body).await {
        let error = change_error(&err);
        if error == ChangeError::Unconfirmed {
            crate::keystore::forget_persisted(core, account_id);
        }
        abandon();
        return Err(error);
    }
    progress(3);
    let committed = core
        .keystore()
        .opaque_password_change_commit(OpaquePasswordChangeCommitArgs {
            account_id: account_id.to_owned(),
            operation_id,
        });
    if matches!(committed, OpaquePasswordChangeCommitResponse::Err { .. }) {
        crate::keystore::forget_persisted(core, account_id);
    }
    progress(4);
    Ok(())
}

pub fn abandon_password_change(core: &Core) {
    core.keystore().abandon_password_change();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ErrorBody;

    #[test]
    fn complete_errors_map_like_the_web() {
        assert_eq!(
            change_error(&ApiError::Unauthorized(None)),
            ChangeError::Expired
        );
        assert_eq!(
            change_error(&ApiError::Validation {
                status: 422,
                body: None
            }),
            ChangeError::Rejected
        );
        assert_eq!(
            change_error(&ApiError::RateLimited {
                retry_after: None,
                body: None
            }),
            ChangeError::RateLimited
        );
        assert_eq!(change_error(&ApiError::Network), ChangeError::Unconfirmed);
        assert_eq!(
            change_error(&ApiError::Server {
                status: 500,
                body: None::<ErrorBody>
            }),
            ChangeError::Server
        );
    }

    #[test]
    fn only_transient_failures_offer_a_retry() {
        assert!(ChangeError::RateLimited.retryable());
        assert!(ChangeError::Unconfirmed.retryable());
        assert!(ChangeError::Server.retryable());
        assert!(ChangeError::Head(Blocked::Held).retryable());
        assert!(!ChangeError::Expired.retryable());
        assert!(!ChangeError::Rejected.retryable());
        assert!(!ChangeError::Locked.retryable());
    }

    #[test]
    fn a_change_token_expires_ten_seconds_early() {
        let token = ChangeToken::new("t", Some(10));
        assert!(token.expired());
        let token = ChangeToken::new("t", Some(600));
        assert!(!token.expired());
    }
}
