use std::sync::Arc;

use serde_json::{Value, json};
use thelemail_keystore::{HeadInputs, PasskeyCheck, PasskeyIdentity};
use thelemail_webauthn::{Error, Secret};
use zeroize::Zeroizing;

use super::{ChangeError, Run, resend};
use crate::Core;
use crate::api::credential_migrations as migrations;
use crate::api::passkeys as api;
use crate::api::{ApiError, ErrorCode};
use crate::passkeys::{self, Authenticator};
use crate::productkeys;
use crate::recovery::offline;
use crate::successor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasskeyStep {
    Create,
    Evaluate,
    Confirm,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasskeyError {
    #[error(transparent)]
    Prompt(#[from] Error),
    #[error("the passkey gives no unlock secret")]
    CannotUnlock,
    #[error(transparent)]
    Change(#[from] ChangeError),
}

impl From<ApiError> for PasskeyError {
    fn from(err: ApiError) -> Self {
        Self::Change(err.into())
    }
}

impl PasskeyError {
    fn leaves_open(&self) -> bool {
        matches!(
            self,
            Self::Prompt(_) | Self::Change(ChangeError::Unconfirmed)
        )
    }
}

pub struct Enrolment {
    run: Run,
    public_key: Value,
    passkey: PasskeyIdentity,
    head: Option<HeadInputs>,
    next: PasskeyStep,
    closed: bool,
}

fn start_error(err: ApiError) -> ChangeError {
    match err.code() {
        Some(ErrorCode::ReauthenticationRequired | ErrorCode::StepUpRequired) => {
            ChangeError::ConfirmNeeded
        }
        _ => err.into(),
    }
}

async fn with_head(core: &Arc<Core>, account_id: &str) -> Result<(), ChangeError> {
    productkeys::require_confirmed(core, account_id).await?;
    if !successor::ensure_head(core, account_id).await? {
        return Err(ChangeError::Rejected);
    }
    if successor::ensure_current(core, account_id).await? {
        offline::refresh_later(core, account_id);
    }
    Ok(())
}

pub async fn start_enrolment(core: &Arc<Core>, account_id: &str) -> Result<Enrolment, ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    with_head(core, account_id).await?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started = resend(|| api::start_enrolment(core.api(), account_id, &operation_id))
        .await
        .map_err(start_error)?;
    let grant = Zeroizing::new(started.started.migration_grant.clone());
    Ok(Enrolment {
        run: Run::new(core, account_id, started.source(), grant, false)?,
        public_key: started.public_key,
        passkey: PasskeyIdentity {
            rp_id: started.rp_id,
            webauthn_credential_id: String::new(),
            prf_input: started.prf_input,
            public_key_hash: None,
        },
        head: None,
        next: PasskeyStep::Create,
        closed: false,
    })
}

impl Enrolment {
    pub fn next(&self) -> PasskeyStep {
        self.next
    }

    pub async fn advance(
        &mut self,
        authenticator: &dyn Authenticator,
        name: &str,
    ) -> Result<PasskeyStep, PasskeyError> {
        let core = self.run.core.clone();
        let _turn = core.credentials().turn.lock().await;
        let reached = match self.next {
            PasskeyStep::Create => self.create(authenticator, name).await,
            PasskeyStep::Evaluate => self.evaluate(authenticator).await,
            PasskeyStep::Confirm => self.confirm(authenticator).await,
            PasskeyStep::Done => Ok(PasskeyStep::Done),
        };
        match reached {
            Ok(PasskeyStep::Done) if self.next != PasskeyStep::Done => {
                self.closed = true;
                self.run.settle().await?;
                core.passkeys()
                    .remember(&self.run.account_id, &self.passkey);
                self.next = PasskeyStep::Done;
            }
            Ok(step) => self.next = step,
            Err(err) => {
                if !err.leaves_open() {
                    self.closed = true;
                    self.run.discard().await;
                }
                return Err(err);
            }
        }
        Ok(self.next)
    }

    pub async fn abandon(self) {
        if !self.closed {
            self.run.discard().await;
        }
    }

    async fn create(
        &mut self,
        authenticator: &dyn Authenticator,
        name: &str,
    ) -> Result<PasskeyStep, PasskeyError> {
        let input = self.passkey.input().ok_or(ChangeError::Server)?;
        let created = authenticator.create(&self.public_key, input).await?;
        let run = &self.run;
        let registered = resend(|| {
            api::register(
                run.core.api(),
                &run.migration_id,
                &run.grant,
                name,
                &created.credential,
            )
        })
        .await?;
        self.passkey.webauthn_credential_id = registered.webauthn_credential_id;
        self.passkey.public_key_hash = Some(registered.public_key_hash);
        if created.refused {
            return Err(PasskeyError::CannotUnlock);
        }
        match created.secret {
            Some(secret) => self.stage(&secret).await,
            None => Ok(PasskeyStep::Evaluate),
        }
    }

    async fn evaluate(
        &mut self,
        authenticator: &dyn Authenticator,
    ) -> Result<PasskeyStep, PasskeyError> {
        let secret = passkeys::evaluate(authenticator, &self.passkey)
            .await?
            .ok_or(PasskeyError::CannotUnlock)?;
        self.stage(&secret).await
    }

    async fn stage(&mut self, secret: &Secret) -> Result<PasskeyStep, PasskeyError> {
        let run = &mut self.run;
        let head = successor::inputs(&run.core, &run.account_id)
            .await
            .map_err(ChangeError::from)?;
        let target = run
            .core
            .keystore()
            .passkey_stage(
                &run.account_id,
                &run.source,
                &self.passkey,
                secret.expose(),
                head.clone(),
            )
            .await
            .map_err(ChangeError::from)?;
        run.head_mark = target.head_mark;
        self.head = Some(head);
        resend(|| {
            api::stage(
                run.core.api(),
                &run.migration_id,
                &run.grant,
                &target.staged,
            )
        })
        .await?;
        Ok(PasskeyStep::Confirm)
    }

    async fn confirm(
        &mut self,
        authenticator: &dyn Authenticator,
    ) -> Result<PasskeyStep, PasskeyError> {
        let run = &self.run;
        let core = &run.core;
        let mut options = api::target_init(core.api(), &run.migration_id, &run.grant).await?;
        let id = passkeys::credential_id(&self.passkey).ok_or(ChangeError::Server)?;
        options["allowCredentials"] = json!([{"type": "public-key", "id": id}]);
        let asserted = authenticator.get(&options, self.passkey.input()).await?;
        let secret = asserted.secret.ok_or(PasskeyError::CannotUnlock)?;
        let target = api::target_complete(
            core.api(),
            &run.migration_id,
            &run.grant,
            &asserted.credential,
        )
        .await?;
        if target.migration_id != run.migration_id {
            return Err(ChangeError::Rejected.into());
        }
        let staged =
            resend(|| api::staged_state(core.api(), &run.migration_id, &target.grant)).await?;
        let secret_bundles = run.staged_bundles(staged.head.as_deref()).await?;
        let head = self.head.clone().ok_or(ChangeError::Server)?;
        let proved = core
            .keystore()
            .passkey_verify(
                &run.account_id,
                &run.source,
                PasskeyCheck {
                    staged: &staged,
                    secret: secret.expose(),
                    head,
                    secret_bundles,
                    challenge: &target.challenge,
                    clock_offset_ms: core.net().clock_offset_ms(),
                },
            )
            .await
            .map_err(ChangeError::from)?;
        resend(|| migrations::prove(core.api(), &run.migration_id, &target.grant, &proved)).await?;
        Ok(PasskeyStep::Done)
    }
}

pub async fn remove(
    core: &Arc<Core>,
    account_id: &str,
    passkey_id: &str,
) -> Result<(), ChangeError> {
    let _turn = core.credentials().turn.lock().await;
    with_head(core, account_id).await?;
    let operation_id = uuid::Uuid::new_v4().to_string();
    let started = resend(|| api::start_removal(core.api(), account_id, &operation_id, passkey_id))
        .await
        .map_err(start_error)?;
    let asked = matches!(
        started.removed_passkeys.as_slice(),
        [only] if only["passkeyId"] == passkey_id
    );
    let grant = Zeroizing::new(started.migration_grant.clone());
    let mut run = Run::new(core, account_id, started.source(), grant, false)?;
    let staged = async {
        if !asked {
            tracing::warn!("credential migration: the server removes another passkey");
            return Err(ChangeError::Rejected);
        }
        let head = successor::inputs(core, account_id).await?;
        let target = core
            .keystore()
            .passkey_remove(account_id, &run.source, head)
            .await?;
        resend(|| api::stage(core.api(), &run.migration_id, &run.grant, &target.staged)).await?;
        Ok(target.head_mark)
    }
    .await;
    run.head_mark = run.guarded(async { staged }).await?;
    run.settle().await
}

#[cfg(test)]
pub(crate) mod tests;
