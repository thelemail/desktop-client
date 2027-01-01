use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thelemail_trust::{Empty, Family, TrustError};
use zeroize::Zeroize as _;

use super::credential::{CredentialError, CredentialProof, HeadInputs, answer};
use super::{Keystore, b64, blocking, login_keys, reopen, trust, with_key_set};
use crate::protocol::StoredAccountKey;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyIdentity {
    pub rp_id: String,
    pub webauthn_credential_id: String,
    pub prf_input: String,
    #[serde(default)]
    pub public_key_hash: Option<String>,
}

impl PasskeyIdentity {
    pub fn of_descriptor(descriptor: &str) -> Option<Self> {
        let raw = b64().decode(descriptor).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    pub fn credential_id(&self) -> Option<Vec<u8>> {
        b64().decode(&self.webauthn_credential_id).ok()
    }

    pub fn input(&self) -> Option<[u8; 32]> {
        b64().decode(&self.prf_input).ok()?.try_into().ok()
    }

    fn request(&self) -> Value {
        json!({
            "rpId": self.rp_id,
            "webauthnCredentialId": self.webauthn_credential_id,
            "prfInput": self.prf_input,
            "publicKeyHash": self.public_key_hash,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedPasskey {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descriptor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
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
pub struct StagedPasskeyTarget {
    #[serde(flatten)]
    pub staged: StagedPasskey,
    #[serde(default)]
    pub head_mark: Option<Value>,
}

pub struct PasskeyCheck<'a> {
    pub staged: &'a StagedPasskey,
    pub secret: &'a [u8; 32],
    pub head: HeadInputs,
    pub secret_bundles: Vec<Value>,
    pub challenge: &'a str,
    pub clock_offset_ms: i64,
}

pub struct PasskeyUnlockArgs<'a> {
    pub account_id: &'a str,
    pub email: String,
    pub staged: &'a StagedPasskey,
    pub passkey: &'a PasskeyIdentity,
    pub secret: &'a [u8; 32],
    pub encrypted_private_key: &'a str,
}

fn wipe(request: &mut Value) {
    if let Some(Value::String(secret)) = request.get_mut("prfOutput") {
        secret.zeroize();
    }
}

async fn ask<T: serde::de::DeserializeOwned + Send + 'static>(
    mut request: Value,
) -> Result<T, CredentialError> {
    blocking(move || {
        let answered = answer(&request);
        wipe(&mut request);
        answered
    })
    .await
    .unwrap_or(Err(CredentialError::Locked))
}

impl Keystore {
    pub async fn passkey_stage(
        &self,
        account_id: &str,
        migration: &Value,
        passkey: &PasskeyIdentity,
        secret: &[u8; 32],
        head: HeadInputs,
    ) -> Result<StagedPasskeyTarget, CredentialError> {
        if !self.opened(account_id) {
            return Err(CredentialError::Locked);
        }
        ask(head.into_request(json!({
            "op": "passkeyStage",
            "accountId": account_id,
            "migration": migration,
            "passkey": passkey.request(),
            "prfOutput": b64().encode(secret),
        })))
        .await
    }

    pub async fn passkey_verify(
        &self,
        account_id: &str,
        migration: &Value,
        check: PasskeyCheck<'_>,
    ) -> Result<CredentialProof, CredentialError> {
        let Some(keys) = self.saved_keys(account_id) else {
            return Err(CredentialError::Locked);
        };
        let mut request = check.head.into_request(json!({
            "op": "passkeyVerify",
            "accountId": account_id,
            "migration": migration,
            "staged": check.staged,
            "prfOutput": b64().encode(check.secret),
            "challenge": check.challenge,
            "serverClockOffsetMs": check.clock_offset_ms,
        }));
        request["successor"]["secretBundles"] = Value::Array(check.secret_bundles);
        ask(with_key_set(request, &keys)).await
    }

    pub async fn passkey_remove(
        &self,
        account_id: &str,
        migration: &Value,
        head: HeadInputs,
    ) -> Result<StagedPasskeyTarget, CredentialError> {
        if !self.opened(account_id) {
            return Err(CredentialError::Locked);
        }
        ask(head.into_request(json!({
            "op": "passkeyRemove",
            "accountId": account_id,
            "migration": migration,
        })))
        .await
    }

    pub fn passkey_unlock(
        &self,
        args: PasskeyUnlockArgs<'_>,
        stored: &[StoredAccountKey],
    ) -> Result<(), TrustError> {
        let keys = login_keys(args.encrypted_private_key, stored);
        let mut request = with_key_set(
            json!({
                "op": "passkeyUnlock",
                "accountId": args.account_id,
                "staged": args.staged,
                "passkey": args.passkey.request(),
                "prfOutput": b64().encode(args.secret),
            }),
            &keys.opened,
        );
        let opened = trust::<Empty>(Family::Session, &request);
        wipe(&mut request);
        opened?;
        if let Some(promoted) = &keys.promoted {
            reopen(args.account_id, promoted);
        }
        self.adopt(args.account_id, args.email);
        Ok(())
    }
}
