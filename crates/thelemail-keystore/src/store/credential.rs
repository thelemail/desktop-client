use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thelemail_trust::{Empty, Family, TrustError};

use crate::protocol::Broadcast;

use super::{Keystore, OpaqueSecret, blocking, start_registration, trust, with_key_set};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error("locked")]
    Locked,
    #[error("refused: {0}")]
    Refused(String),
}

impl From<TrustError> for CredentialError {
    fn from(err: TrustError) -> Self {
        Self::Refused(err.message().to_owned())
    }
}

#[derive(Debug, Clone)]
pub struct HeadInputs {
    pub product_keys: Value,
    pub product_bundles: Vec<Value>,
    pub successor: Value,
    pub head_mark: Option<Value>,
}

impl HeadInputs {
    pub(super) fn into_request(self, mut request: Value) -> Value {
        request["productKeys"] = self.product_keys;
        request["productBundles"] = Value::Array(self.product_bundles);
        request["successor"] = self.successor;
        request["headMark"] = self.head_mark.unwrap_or(Value::Null);
        request
    }
}

#[derive(Debug)]
pub struct CredentialTarget {
    pub operation_id: String,
    pub registration_request: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedCredential {
    pub opaque_record: String,
    pub opaque_params_version: i64,
    pub wrapped_master_key: String,
    pub master_key_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_mac: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authority_signature: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedTarget {
    #[serde(flatten)]
    pub staged: StagedCredential,
    #[serde(default)]
    pub head_mark: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct CredentialProof {
    pub proof: String,
    pub signature: String,
}

#[derive(Deserialize)]
struct Drift {
    drift: bool,
}

pub(super) fn answer<T: serde::de::DeserializeOwned>(
    request: &Value,
) -> Result<T, CredentialError> {
    let answer: Value = trust(Family::Session, request)?;
    if let Some(reason) = answer.get("refused").and_then(Value::as_str) {
        return Err(CredentialError::Refused(reason.to_owned()));
    }
    serde_json::from_value(answer).map_err(|err| CredentialError::Refused(err.to_string()))
}

pub struct CredentialCheck<'a> {
    pub operation_id: &'a str,
    pub staged: &'a StagedCredential,
    pub secret_bundles: Vec<Value>,
    pub challenge: &'a str,
    pub clock_offset_ms: i64,
}

impl Keystore {
    pub fn credential_target_start(
        &self,
        account_id: &str,
        secret: OpaqueSecret<'_>,
    ) -> Result<CredentialTarget, CredentialError> {
        if !self.opened(account_id) {
            return Err(CredentialError::Locked);
        }
        let start = start_registration(secret)?;
        Ok(CredentialTarget {
            operation_id: start.operation_id,
            registration_request: start.message,
        })
    }

    pub async fn credential_target_stage(
        &self,
        account_id: &str,
        target: &CredentialTarget,
        registration_response: &str,
        migration: &Value,
        head: Option<HeadInputs>,
    ) -> Result<StagedTarget, CredentialError> {
        let Some(keys) = self.saved_keys(account_id) else {
            return Err(CredentialError::Locked);
        };
        let request = with_key_set(
            json!({
                "op": "migrationStage",
                "accountId": account_id,
                "operationId": target.operation_id,
                "message": registration_response,
                "migration": migration,
            }),
            &keys,
        );
        let request = match head {
            Some(head) => head.into_request(request),
            None => request,
        };
        let _permit = self.ksf_permit.acquire().await.expect("ksf permit");
        blocking(move || answer(&request))
            .await
            .unwrap_or(Err(CredentialError::Locked))
    }

    pub async fn credential_target_verify(
        &self,
        account_id: &str,
        migration: &Value,
        check: CredentialCheck<'_>,
    ) -> Result<CredentialProof, CredentialError> {
        let Some(keys) = self.saved_keys(account_id) else {
            return Err(CredentialError::Locked);
        };
        let request = with_key_set(
            json!({
                "op": "migrationVerify",
                "accountId": account_id,
                "operationId": check.operation_id,
                "migration": migration,
                "staged": check.staged,
                "successor": { "secretBundles": check.secret_bundles },
                "challenge": check.challenge,
                "serverClockOffsetMs": check.clock_offset_ms,
            }),
            &keys,
        );
        blocking(move || answer(&request))
            .await
            .unwrap_or(Err(CredentialError::Locked))
    }

    pub fn credential_target_commit(
        &self,
        account_id: &str,
        migration: &Value,
    ) -> Result<(), CredentialError> {
        if !self.opened(account_id) {
            return Err(CredentialError::Locked);
        }
        trust::<Empty>(
            Family::Session,
            &json!({"op": "migrationCommit", "accountId": account_id, "migration": migration}),
        )?;
        if let Some(email) = self.email_of(account_id) {
            self.emit(Broadcast::VaultChanged {
                account_id: account_id.to_owned(),
                email,
            });
        }
        Ok(())
    }

    pub fn credential_target_abandon(&self, account_id: &str) {
        let _ = trust::<Empty>(
            Family::Session,
            &json!({"op": "migrationAbandon", "accountId": account_id}),
        );
    }

    pub fn head_drift(
        &self,
        account_id: &str,
        product_keys: &Value,
        successor: &Value,
    ) -> Result<bool, CredentialError> {
        answer::<Drift>(&json!({
            "op": "headDrift",
            "accountId": account_id,
            "productKeys": product_keys,
            "successor": successor,
        }))
        .map(|d| d.drift)
    }

    pub async fn build_successor(
        &self,
        account_id: &str,
        head: HeadInputs,
    ) -> Result<Value, CredentialError> {
        let request = head.into_request(json!({"op": "buildSuccessor", "accountId": account_id}));
        blocking(move || answer(&request))
            .await
            .unwrap_or(Err(CredentialError::Locked))
    }

    pub async fn build_bootstrap(
        &self,
        account_id: &str,
        state: Value,
        head_mark: Option<Value>,
        clock_offset_ms: i64,
    ) -> Result<Value, CredentialError> {
        if !self.opened(account_id) {
            return Err(CredentialError::Locked);
        }
        let request = json!({
            "op": "buildBootstrap", "accountId": account_id, "successor": state,
            "headMark": head_mark, "serverClockOffsetMs": clock_offset_ms,
        });
        blocking(move || answer(&request))
            .await
            .unwrap_or(Err(CredentialError::Locked))
    }
}
