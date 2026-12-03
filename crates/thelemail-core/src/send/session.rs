use std::collections::HashMap;
use std::sync::Arc;

use super::dispatch::{Delivered, DispatchOptions, Sent, dispatch_send};
use super::error::SendError;
use super::guards::{SendGuard, pending_send_guards};
use super::internal::{ComposeInput, SendingAccount};
use super::resolve::AcceptedKeys;
use crate::Core;
use crate::account::settings::Composing;
use crate::api::external_keys;
use crate::trust::enc::{Approved, EncStatus};
use crate::trust::send_block::{ExternalKeyChange, KeyChange};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardStep {
    Settle,
    Confirm(Vec<SendGuard>),
    Send,
}

#[derive(Debug, Default)]
pub struct SendSession {
    accepted_keys: AcceptedKeys,
    delivered: Delivered,
    approved: HashMap<String, Approved>,
    attempts: u32,
    pending_scheduled_at: Option<String>,
    error: Option<SendError>,
}

pub fn needs_settle(statuses: &[Option<EncStatus>]) -> bool {
    statuses
        .iter()
        .any(|s| matches!(s, None | Some(EncStatus::Checking | EncStatus::Failed)))
}

impl SendSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn error(&self) -> Option<&SendError> {
        self.error.as_ref()
    }

    pub fn pending_scheduled_at(&self) -> Option<&str> {
        self.pending_scheduled_at.as_deref()
    }

    pub fn guard_step(
        &mut self,
        settled: bool,
        approvals: HashMap<String, Approved>,
        settings: &Composing,
        statuses: &[Option<EncStatus>],
        subject: Option<&str>,
    ) -> GuardStep {
        if !settled && needs_settle(statuses) {
            return GuardStep::Settle;
        }
        self.approved = approvals;
        let guards = pending_send_guards(settings, statuses, subject);
        if guards.is_empty() {
            GuardStep::Send
        } else {
            GuardStep::Confirm(guards)
        }
    }

    pub fn options(&self) -> DispatchOptions {
        DispatchOptions {
            accepted_keys: self.accepted_keys.clone(),
            approved: Some(self.approved.clone()),
            delivered: self.delivered.clone(),
        }
    }

    pub fn begin(&mut self, scheduled_at: Option<Option<String>>) -> Option<String> {
        if let Some(when) = scheduled_at {
            self.pending_scheduled_at = when;
        }
        self.error = None;
        self.pending_scheduled_at.clone()
    }

    pub fn finish(&mut self, result: Result<Sent, SendError>) -> Result<Sent, SendError> {
        match &result {
            Ok(_) => {
                self.attempts = 0;
                self.pending_scheduled_at = None;
                self.error = None;
            }
            Err(err) => {
                self.attempts = match err {
                    SendError::Encrypt(_) => self.attempts + 1,
                    _ => 0,
                };
                self.error = Some(err.clone());
            }
        }
        result
    }

    pub async fn send(
        &mut self,
        core: &Arc<Core>,
        account: &SendingAccount,
        input: &ComposeInput,
        scheduled_at: Option<Option<String>>,
    ) -> Result<Sent, SendError> {
        let when = self.begin(scheduled_at);
        let input = ComposeInput {
            scheduled_at: when,
            ..input.clone()
        };
        let result = dispatch_send(core, account, &input, &self.options()).await;
        self.finish(result)
    }

    pub fn trust_key_change(&mut self, change: &KeyChange) {
        self.accepted_keys.insert(
            change.address.clone(),
            change.current_fingerprint_hex.clone(),
        );
    }

    pub async fn accept_external_key(
        &mut self,
        core: &Arc<Core>,
        account_id: &str,
        change: &ExternalKeyChange,
    ) -> Result<(), SendError> {
        match external_keys::accept(
            core.api(),
            account_id,
            &change.address,
            &change.current_fingerprint_b64,
        )
        .await
        {
            Ok(_) => Ok(()),
            Err(_) => {
                let err = SendError::Unknown {
                    message: Some(thelemail_i18n::m::mail_compose_accept_key_failed().to_owned()),
                };
                self.error = Some(err.clone());
                Err(err)
            }
        }
    }

    pub fn clear(&mut self) {
        self.delivered.forget();
        self.error = None;
        self.attempts = 0;
        self.pending_scheduled_at = None;
    }

    pub fn dismiss(&mut self) {
        self.error = None;
    }

    pub fn wants_recheck(&self) -> bool {
        matches!(self.error, Some(SendError::EncryptionDowngrade { .. }))
    }
}
