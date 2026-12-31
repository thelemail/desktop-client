use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::session::{CodeKind, TwoFactorPending};
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Init {
    pub challenge_id: String,
    pub account_id: String,
    pub ke2: String,
}

#[derive(Serialize)]
struct InitRequest<'a> {
    email: &'a str,
    ke1: &'a str,
}

pub async fn init(api: Api<'_>, email: &str, ke1: &str) -> Result<Init, ApiError> {
    let call = Call::post("/v1/auth/recovery/v2/init").json(&InitRequest { email, ke1 });
    api.public(call).await
}

#[derive(Debug, Default, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryGrant {
    #[serde(default)]
    pub encrypted_private_key: String,
    #[serde(default)]
    pub wrapped_master_key: String,
    #[serde(default)]
    pub reset_token: String,
    #[serde(default)]
    #[zeroize(skip)]
    pub reset_token_expires_in_seconds: u64,
}

impl RecoveryGrant {
    pub fn is_complete(&self) -> bool {
        !self.encrypted_private_key.is_empty()
            && !self.wrapped_master_key.is_empty()
            && !self.reset_token.is_empty()
    }
}

#[derive(Debug)]
pub enum RecoveryStep {
    Grant(RecoveryGrant),
    TwoFactor(TwoFactorPending),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompleteResponse {
    #[serde(default)]
    two_factor: Option<TwoFactorPending>,
    #[serde(flatten)]
    grant: RecoveryGrant,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct CompleteRequest {
    challenge_id: String,
    ke3: String,
}

pub async fn complete(
    api: Api<'_>,
    challenge_id: &str,
    ke3: &str,
) -> Result<RecoveryStep, ApiError> {
    let request = CompleteRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
    };
    let call = Call::post("/v1/auth/recovery/v2/complete").json(&request);
    let mut response: CompleteResponse = api.public(call).await?;
    Ok(match response.two_factor.take() {
        Some(pending) => RecoveryStep::TwoFactor(pending),
        None => RecoveryStep::Grant(std::mem::take(&mut response.grant)),
    })
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct VerifyRequest {
    pending_token: String,
    code: String,
}

pub async fn verify_two_factor(
    api: Api<'_>,
    kind: CodeKind,
    pending_token: &str,
    code: &str,
) -> Result<RecoveryGrant, ApiError> {
    let path = match kind {
        CodeKind::Totp => "/v1/auth/2fa/totp/verify",
        CodeKind::Backup => "/v1/auth/2fa/backup-code/verify",
    };
    let request = VerifyRequest {
        pending_token: pending_token.to_owned(),
        code: code.to_owned(),
    };
    api.public(Call::post(path).json(&request)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_factor_answer_carries_no_grant() {
        let raw = r#"{"twoFactor":{"pendingToken":"p","expiresInSeconds":300,"methods":["totp"]}}"#;
        let mut parsed: CompleteResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.two_factor.take().unwrap().pending_token, "p");
        assert!(!parsed.grant.is_complete());
    }

    #[test]
    fn a_recovery_grant_needs_the_key_and_the_token() {
        let raw = r#"{"scope":"recovery","accountId":"a","encryptedPrivateKey":"k","wrappedMasterKey":"w","opaqueParamsVersion":1,"resetToken":"r","resetTokenExpiresInSeconds":600}"#;
        let grant: RecoveryGrant = serde_json::from_str(raw).unwrap();
        assert!(grant.is_complete());
        assert_eq!(grant.reset_token_expires_in_seconds, 600);
        let partial: RecoveryGrant =
            serde_json::from_str(r#"{"encryptedPrivateKey":"k","wrappedMasterKey":"w"}"#).unwrap();
        assert!(!partial.is_complete());
    }
}
