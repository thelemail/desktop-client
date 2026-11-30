use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::session::{CodeKind, TwoFactorPending};
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpaqueInit {
    pub challenge_id: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub ke2: Option<String>,
}

impl OpaqueInit {
    pub fn opaque(&self) -> Option<(&str, &str)> {
        match (self.account_id.as_deref(), self.ke2.as_deref()) {
            (Some(id), Some(ke2)) if !id.is_empty() && !ke2.is_empty() => Some((id, ke2)),
            _ => None,
        }
    }
}

#[derive(Serialize)]
struct OpaqueInitRequest<'a> {
    email: &'a str,
    ke1: &'a str,
}

pub async fn opaque_init(api: Api<'_>, email: &str, ke1: &str) -> Result<OpaqueInit, ApiError> {
    let call = Call::post("/v1/auth/recovery/opaque/init").json(&OpaqueInitRequest { email, ke1 });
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
struct OpaqueCompleteResponse {
    #[serde(default)]
    two_factor: Option<TwoFactorPending>,
    #[serde(flatten)]
    grant: RecoveryGrant,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct OpaqueCompleteRequest {
    challenge_id: String,
    ke3: String,
}

pub async fn opaque_complete(
    api: Api<'_>,
    challenge_id: &str,
    ke3: &str,
) -> Result<RecoveryStep, ApiError> {
    let request = OpaqueCompleteRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
    };
    let call = Call::post("/v1/auth/recovery/opaque/complete").json(&request);
    let mut response: OpaqueCompleteResponse = api.public(call).await?;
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

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationResponse {
    registration_response: String,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct ResetRegistrationRequest {
    reset_token: String,
    registration_request: String,
}

pub async fn reset_registration_init(
    api: Api<'_>,
    reset_token: &str,
    registration_request: &str,
) -> Result<String, ApiError> {
    let request = ResetRegistrationRequest {
        reset_token: reset_token.to_owned(),
        registration_request: registration_request.to_owned(),
    };
    let call = Call::post("/v1/auth/recovery/reset-opaque/registration-init").json(&request);
    let response: RegistrationResponse = api.public(call).await?;
    Ok(response.registration_response)
}

#[derive(Debug, Clone, Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Rewrapped {
    pub opaque_record: String,
    pub wrapped_master_key: String,
    pub master_key_id: String,
    #[zeroize(skip)]
    pub opaque_params_version: u32,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct ResetRequest<'a> {
    reset_token: String,
    #[serde(flatten)]
    #[zeroize(skip)]
    rewrapped: &'a Rewrapped,
}

pub async fn reset_opaque(
    api: Api<'_>,
    reset_token: &str,
    rewrapped: &Rewrapped,
) -> Result<(), ApiError> {
    let request = ResetRequest {
        reset_token: reset_token.to_owned(),
        rewrapped,
    };
    api.public_empty(Call::post("/v1/auth/recovery/reset-opaque").json(&request))
        .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupRegistrationRequest<'a> {
    registration_request: &'a str,
}

pub async fn setup_registration_init(
    api: Api<'_>,
    account_id: &str,
    registration_request: &str,
) -> Result<String, ApiError> {
    let call =
        Call::post("/v1/auth/recovery/opaque/registration-init").json(&SetupRegistrationRequest {
            registration_request,
        });
    let response: RegistrationResponse = api.json(account_id, call).await?;
    Ok(response.registration_response)
}

pub async fn setup_opaque(
    api: Api<'_>,
    account_id: &str,
    rewrapped: &Rewrapped,
) -> Result<(), ApiError> {
    let call = Call::post("/v1/auth/recovery/setup-opaque").json(rewrapped);
    api.empty(account_id, call).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_factor_answer_carries_no_grant() {
        let raw = r#"{"twoFactor":{"pendingToken":"p","expiresInSeconds":300,"methods":["totp"]}}"#;
        let mut parsed: OpaqueCompleteResponse = serde_json::from_str(raw).unwrap();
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

    #[test]
    fn a_reset_sends_the_token_beside_the_rewrapped_key() {
        let rewrapped = Rewrapped {
            opaque_record: "r".into(),
            wrapped_master_key: "w".into(),
            master_key_id: "m".into(),
            opaque_params_version: 1,
        };
        let request = ResetRequest {
            reset_token: "t".into(),
            rewrapped: &rewrapped,
        };
        assert_eq!(
            serde_json::to_value(&request).unwrap(),
            serde_json::json!({"resetToken": "t", "opaqueRecord": "r", "wrappedMasterKey": "w", "masterKeyId": "m", "opaqueParamsVersion": 1})
        );
    }
}
