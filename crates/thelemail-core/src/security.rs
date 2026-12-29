use std::sync::Arc;
use std::time::Duration;

use thelemail_keystore::{
    AuthScheme, OpaqueFinishAuthArgs, OpaqueFinishAuthResponse, OpaqueStartAuthArgs,
};
use zeroize::Zeroizing;

use crate::Core;
use crate::api::ApiError;
use crate::api::session::Rotated;
use crate::api::twofactor::{self, EnrollAction, Proof};
use crate::signin::StepUpError;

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
