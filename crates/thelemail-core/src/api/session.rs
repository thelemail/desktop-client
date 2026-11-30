use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::wire::wire_enum;
use super::{Api, ApiError, Call};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistentHalf {
    server_half: String,
}

pub async fn persistent_half(
    api: Api<'_>,
    account_id: &str,
) -> Result<Zeroizing<String>, ApiError> {
    let call = Call::post("/v1/auth/session/persistent-half")
        .anonymous()
        .csrf();
    let half: PersistentHalf = api.json(account_id, call).await?;
    Ok(Zeroizing::new(half.server_half))
}

pub async fn logout(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    let call = Call::post("/v1/auth/logout").anonymous().csrf();
    api.empty(account_id, call).await
}

pub async fn logout_all(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    let call = Call::post("/v1/auth/logout/all").anonymous().csrf();
    api.empty(account_id, call).await
}

wire_enum!(TwoFactorMethod {
    Totp => "totp",
    Webauthn => "webauthn",
    BackupCode => "backupCode",
});

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginInit {
    pub challenge_id: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub ke2: Option<String>,
    #[serde(default)]
    pub proof_challenge: Option<serde_json::Value>,
}

impl LoginInit {
    pub fn opaque(&self) -> Option<(&str, &str)> {
        match (self.account_id.as_deref(), self.ke2.as_deref()) {
            (Some(id), Some(ke2)) if !id.is_empty() && !ke2.is_empty() => Some((id, ke2)),
            _ => None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoginInitRequest<'a> {
    email: &'a str,
    ke1: &'a str,
}

pub async fn login_init(api: Api<'_>, email: &str, ke1: &str) -> Result<LoginInit, ApiError> {
    api.public(Call::post("/v1/auth/login/init").json(&LoginInitRequest { email, ke1 }))
        .await
}

#[derive(Debug, Default, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct SessionGrant {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub expires_in_seconds: u64,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub csrf_token: Option<String>,
    #[serde(default)]
    pub encrypted_private_key: String,
    #[serde(default)]
    pub wrapped_master_key: String,
    #[serde(default)]
    pub master_key_id: String,
    #[serde(default)]
    pub opaque_params_version: Option<i64>,
    #[serde(default)]
    pub server_half: Option<String>,
    #[serde(default)]
    pub staged: bool,
    #[serde(default)]
    pub migration_finalize_grant: Option<String>,
}

impl SessionGrant {
    pub fn is_complete(&self) -> bool {
        !self.account_id.is_empty()
            && !self.access_token.is_empty()
            && self.expires_in_seconds > 0
            && !self.encrypted_private_key.is_empty()
            && !self.wrapped_master_key.is_empty()
            && !self.master_key_id.is_empty()
    }
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorPending {
    pub pending_token: String,
    #[serde(default)]
    #[zeroize(skip)]
    pub expires_in_seconds: u64,
    #[serde(default)]
    #[zeroize(skip)]
    pub methods: Vec<TwoFactorMethod>,
}

#[derive(Debug)]
pub enum LoginStep {
    Grant(SessionGrant),
    TwoFactor(TwoFactorPending),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginCompleteResponse {
    #[serde(default)]
    two_factor: Option<TwoFactorPending>,
    #[serde(flatten)]
    grant: SessionGrant,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct LoginCompleteRequest {
    challenge_id: String,
    ke3: String,
    enroll_persistent_session: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    proof: Option<String>,
}

pub async fn login_complete(
    api: Api<'_>,
    challenge_id: &str,
    ke3: &str,
    remember: bool,
    proof: Option<&str>,
) -> Result<LoginStep, ApiError> {
    let request = LoginCompleteRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
        enroll_persistent_session: remember,
        proof: proof.map(str::to_owned),
    };
    let call = Call::post("/v1/auth/login/complete").json(&request);
    let mut response: LoginCompleteResponse = api.public(call).await?;
    Ok(match response.two_factor.take() {
        Some(pending) => LoginStep::TwoFactor(pending),
        None => LoginStep::Grant(std::mem::take(&mut response.grant)),
    })
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct VerifyRequest<'a> {
    #[zeroize(skip)]
    pending_token: &'a str,
    code: String,
    enroll_persistent_session: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeKind {
    Totp,
    Backup,
}

pub async fn verify_two_factor(
    api: Api<'_>,
    kind: CodeKind,
    pending_token: &str,
    code: &str,
    remember: bool,
) -> Result<SessionGrant, ApiError> {
    let path = match kind {
        CodeKind::Totp => "/v1/auth/2fa/totp/verify",
        CodeKind::Backup => "/v1/auth/2fa/backup-code/verify",
    };
    let request = VerifyRequest {
        pending_token,
        code: code.to_owned(),
        enroll_persistent_session: remember,
    };
    api.public(Call::post(path).json(&request)).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepUpInit {
    pub challenge_id: String,
    pub ke2: String,
}

#[derive(Serialize)]
struct StepUpInitRequest<'a> {
    ke1: &'a str,
}

pub async fn step_up_init(
    api: Api<'_>,
    account_id: &str,
    ke1: &str,
) -> Result<StepUpInit, ApiError> {
    let call = Call::post("/v1/auth/step-up/opaque/init")
        .json(&StepUpInitRequest { ke1 })
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct CodeProof {
    #[zeroize(skip)]
    method: &'static str,
    code: String,
}

impl CodeProof {
    pub fn new(kind: CodeKind, code: &str) -> Self {
        match kind {
            CodeKind::Totp => Self {
                method: "totp",
                code: code.to_owned(),
            },
            CodeKind::Backup => Self {
                method: "backupCode",
                code: code.trim().to_owned(),
            },
        }
    }
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct StepUpConfirmRequest<'a> {
    challenge_id: String,
    ke3: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    proof: Option<&'a CodeProof>,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Rotated {
    pub access_token: String,
    pub expires_in_seconds: u64,
    pub account_id: String,
    #[serde(default)]
    pub csrf_token: Option<String>,
}

pub async fn step_up_confirm(
    api: Api<'_>,
    account_id: &str,
    challenge_id: &str,
    ke3: &str,
    proof: Option<&CodeProof>,
) -> Result<Rotated, ApiError> {
    let request = StepUpConfirmRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
        proof,
    };
    let call = Call::post("/v1/auth/step-up/opaque/confirm")
        .json(&request)
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TotpState {
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCodes {
    #[serde(default)]
    pub remaining: u64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TwoFactorStatus {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub totp: Option<TotpState>,
    #[serde(default)]
    pub webauthn_credentials: Vec<serde_json::Value>,
    #[serde(default)]
    pub backup_codes: Option<BackupCodes>,
}

impl TwoFactorStatus {
    pub fn methods(&self) -> Vec<TwoFactorMethod> {
        let mut out = Vec::new();
        if !self.webauthn_credentials.is_empty() {
            out.push(TwoFactorMethod::Webauthn);
        }
        if self.totp.as_ref().is_some_and(|t| t.active) {
            out.push(TwoFactorMethod::Totp);
        }
        if self.backup_codes.as_ref().is_some_and(|b| b.remaining > 0) {
            out.push(TwoFactorMethod::BackupCode);
        }
        out
    }
}

pub async fn two_factor_status(
    api: Api<'_>,
    account_id: &str,
) -> Result<TwoFactorStatus, ApiError> {
    api.json(account_id, Call::get("/v1/2fa").without_reauth())
        .await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct FinalizeRequest {
    finalize_token: String,
}

pub async fn migration_finalize(api: Api<'_>, finalize_token: &str) -> Result<(), ApiError> {
    let request = FinalizeRequest {
        finalize_token: finalize_token.to_owned(),
    };
    let call = Call::post("/v1/auth/migration/finalize").json(&request);
    api.public_empty(call).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStatus {
    pub auth_scheme: String,
    #[serde(default)]
    pub migration_state: Option<String>,
    #[serde(default)]
    pub master_key_id: Option<String>,
}

pub async fn migration_status(api: Api<'_>, account_id: &str) -> Result<MigrationStatus, ApiError> {
    api.json(account_id, Call::get("/v1/auth/migration/status"))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_two_factor_answer_carries_no_grant() {
        let raw = r#"{"accountId":"a","twoFactor":{"pendingToken":"p","expiresInSeconds":300,"methods":["totp","backupCode","passkey"]}}"#;
        let mut parsed: LoginCompleteResponse = serde_json::from_str(raw).unwrap();
        let pending = parsed.two_factor.take().expect("two factor");
        assert_eq!(pending.pending_token, "p");
        assert_eq!(
            pending.methods,
            vec![
                TwoFactorMethod::Totp,
                TwoFactorMethod::BackupCode,
                TwoFactorMethod::Other("passkey".into())
            ]
        );
        assert!(!parsed.grant.is_complete());
    }

    #[test]
    fn a_grant_is_complete_only_with_every_unlock_field() {
        let raw = r#"{"accessToken":"t","expiresInSeconds":900,"accountId":"a","encryptedPrivateKey":"k","wrappedMasterKey":"w","masterKeyId":"m","serverHalf":"h"}"#;
        let parsed: LoginCompleteResponse = serde_json::from_str(raw).unwrap();
        assert!(parsed.two_factor.is_none());
        assert!(parsed.grant.is_complete());
        assert_eq!(parsed.grant.server_half.as_deref(), Some("h"));
        let partial: SessionGrant =
            serde_json::from_str(r#"{"accessToken":"t","expiresInSeconds":900,"accountId":"a","encryptedPrivateKey":"k"}"#)
                .unwrap();
        assert!(!partial.is_complete());
    }

    #[test]
    fn an_srp_challenge_is_not_opaque() {
        let srp: LoginInit = serde_json::from_str(
            r#"{"challengeId":"c","challengeTtlSeconds":60,"salt":"s","modulus":"m","serverPublicEphemeral":"b"}"#,
        )
        .unwrap();
        assert!(srp.opaque().is_none());
        let opaque: LoginInit =
            serde_json::from_str(r#"{"challengeId":"c","accountId":"a","ke2":"k"}"#).unwrap();
        assert_eq!(opaque.opaque(), Some(("a", "k")));
    }

    #[test]
    fn a_backup_code_proof_is_trimmed() {
        let proof = CodeProof::new(CodeKind::Backup, "  ABCD-EFGH \n");
        assert_eq!(
            serde_json::to_value(&proof).unwrap(),
            serde_json::json!({"method": "backupCode", "code": "ABCD-EFGH"})
        );
        let totp = CodeProof::new(CodeKind::Totp, "123456");
        assert_eq!(
            serde_json::to_value(&totp).unwrap(),
            serde_json::json!({"method": "totp", "code": "123456"})
        );
    }

    #[test]
    fn enrolled_methods_follow_the_web_order() {
        let status: TwoFactorStatus = serde_json::from_str(
            r#"{"enabled":true,"totp":{"active":true,"createdAt":"t"},"webauthnCredentials":[{}],"backupCodes":{"remaining":0,"outdated":false}}"#,
        )
        .unwrap();
        assert_eq!(
            status.methods(),
            vec![TwoFactorMethod::Webauthn, TwoFactorMethod::Totp]
        );
    }
}
