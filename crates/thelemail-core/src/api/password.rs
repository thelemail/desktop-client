use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::session::TwoFactorPending;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeInit {
    pub challenge_id: String,
    pub ke2: String,
}

#[derive(Serialize)]
struct InitRequest<'a> {
    ke1: &'a str,
}

pub async fn init(api: Api<'_>, account_id: &str, ke1: &str) -> Result<ChangeInit, ApiError> {
    let call = Call::post("/v1/auth/password/opaque/init")
        .json(&InitRequest { ke1 })
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct VerifyRequest {
    challenge_id: String,
    ke3: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verified {
    #[serde(default)]
    pub change_token: Option<String>,
    #[serde(default)]
    pub change_token_expires_in_seconds: Option<u64>,
    #[serde(default)]
    pub two_factor: Option<TwoFactorPending>,
}

impl Drop for Verified {
    fn drop(&mut self) {
        self.change_token.zeroize();
    }
}

pub async fn verify(
    api: Api<'_>,
    account_id: &str,
    challenge_id: &str,
    ke3: &str,
) -> Result<Verified, ApiError> {
    let request = VerifyRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
    };
    let call = Call::post("/v1/auth/password/opaque/verify")
        .json(&request)
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationRequest<'a> {
    registration_request: &'a str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistrationResponse {
    registration_response: String,
}

pub async fn registration_init(
    api: Api<'_>,
    account_id: &str,
    registration_request: &str,
) -> Result<String, ApiError> {
    let call = Call::post("/v1/auth/password/opaque/registration-init")
        .json(&RegistrationRequest {
            registration_request,
        })
        .without_reauth();
    let response: RegistrationResponse = api.json(account_id, call).await?;
    Ok(response.registration_response)
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Complete {
    pub change_token: String,
    pub opaque_record: String,
    pub wrapped_master_key: String,
    pub master_key_id: String,
    #[zeroize(skip)]
    pub opaque_params_version: i64,
}

pub async fn complete(api: Api<'_>, account_id: &str, body: &Complete) -> Result<(), ApiError> {
    let call = Call::post("/v1/auth/password/complete-opaque")
        .json(body)
        .without_reauth();
    api.empty(account_id, call).await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct CodeRequest<'a> {
    #[zeroize(skip)]
    pending_token: &'a str,
    code: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondFactor {
    pub scope: String,
    #[serde(default)]
    pub change_token: Option<String>,
    #[serde(default)]
    pub change_token_expires_in_seconds: Option<u64>,
}

impl Drop for SecondFactor {
    fn drop(&mut self) {
        self.change_token.zeroize();
    }
}

pub async fn verify_code(
    api: Api<'_>,
    kind: super::session::CodeKind,
    pending_token: &str,
    code: &str,
) -> Result<SecondFactor, ApiError> {
    let path = match kind {
        super::session::CodeKind::Totp => "/v1/auth/2fa/totp/verify",
        super::session::CodeKind::Backup => "/v1/auth/2fa/backup-code/verify",
    };
    let request = CodeRequest {
        pending_token,
        code: code.trim().to_owned(),
    };
    api.public(Call::post(path).json(&request)).await
}
