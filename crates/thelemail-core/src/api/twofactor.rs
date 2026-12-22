use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use super::session::Rotated;
use super::wire::wire_enum;
use super::{Api, ApiError, Call};

wire_enum!(CredentialKind {
    Platform => "platform",
    SecurityKey => "security_key",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    pub id: String,
    pub name: String,
    pub kind: CredentialKind,
    pub created_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
    #[serde(default)]
    pub backup_state: Option<bool>,
    #[serde(default)]
    pub user_verified: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Totp {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupCodes {
    #[serde(default)]
    pub remaining: u64,
    #[serde(default)]
    pub outdated: bool,
    #[serde(default)]
    pub generated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub totp: Option<Totp>,
    #[serde(default)]
    pub webauthn_credentials: Vec<Credential>,
    #[serde(default)]
    pub backup_codes: Option<BackupCodes>,
}

impl Status {
    pub fn totp_active(&self) -> bool {
        self.totp.as_ref().is_some_and(|t| t.active)
    }

    pub fn factor_count(&self) -> usize {
        usize::from(self.totp_active()) + self.webauthn_credentials.len()
    }
}

pub async fn status(api: Api<'_>, account_id: &str) -> Result<Status, ApiError> {
    api.json(account_id, Call::get("/v1/2fa").without_reauth())
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EnrollAction {
    #[serde(rename = "totp_enroll")]
    Totp,
    #[serde(rename = "webauthn_enroll")]
    Webauthn,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrollInit {
    pub challenge_id: String,
    pub ke2: String,
}

#[derive(Serialize)]
struct EnrollInitRequest<'a> {
    action: EnrollAction,
    ke1: &'a str,
}

pub async fn enroll_init(
    api: Api<'_>,
    account_id: &str,
    action: EnrollAction,
    ke1: &str,
) -> Result<EnrollInit, ApiError> {
    let call = Call::post("/v1/2fa/step-up/opaque/init")
        .json(&EnrollInitRequest { action, ke1 })
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Debug, Clone, Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Proof {
    #[zeroize(skip)]
    method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proof_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    credential: Option<Value>,
}

impl Proof {
    pub fn totp(code: &str) -> Self {
        Self {
            method: "totp",
            code: Some(code.to_owned()),
            proof_token: None,
            credential: None,
        }
    }

    pub fn backup(code: &str) -> Self {
        Self {
            method: "backupCode",
            code: Some(code.trim().to_owned()),
            proof_token: None,
            credential: None,
        }
    }

    pub fn webauthn(proof_token: &str, credential: Value) -> Self {
        Self {
            method: "webauthn",
            code: None,
            proof_token: Some(proof_token.to_owned()),
            credential: Some(credential),
        }
    }
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct EnrollConfirmRequest<'a> {
    #[zeroize(skip)]
    action: EnrollAction,
    challenge_id: String,
    ke3: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    proof: Option<&'a Proof>,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub grant: String,
    #[serde(default)]
    pub grant_expires_in_seconds: u64,
}

pub async fn enroll_confirm(
    api: Api<'_>,
    account_id: &str,
    action: EnrollAction,
    challenge_id: &str,
    ke3: &str,
    proof: Option<&Proof>,
) -> Result<Grant, ApiError> {
    let request = EnrollConfirmRequest {
        action,
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
        proof,
    };
    let call = Call::post("/v1/2fa/step-up/opaque/confirm")
        .json(&request)
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

#[derive(Serialize)]
struct GrantRequest<'a> {
    grant: &'a str,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct TotpSetup {
    pub otpauth_url: String,
    pub qr_png_base64: String,
}

impl TotpSetup {
    pub fn qr_png(&self) -> Option<Vec<u8>> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(self.qr_png_base64.trim().as_bytes())
            .ok()
    }

    pub fn secret(&self) -> Option<Zeroizing<String>> {
        let url = url::Url::parse(&self.otpauth_url).ok()?;
        url.query_pairs()
            .find(|(k, _)| k == "secret")
            .map(|(_, v)| Zeroizing::new(v.into_owned()))
    }
}

pub async fn totp_init(api: Api<'_>, account_id: &str, grant: &str) -> Result<TotpSetup, ApiError> {
    let call = Call::post("/v1/2fa/totp/init").json(&GrantRequest { grant });
    api.json(account_id, call).await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct TotpActivateRequest {
    code: String,
    grant: String,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Activated {
    pub session: Rotated,
    #[serde(default)]
    pub backup_codes: Option<Vec<String>>,
}

pub async fn totp_activate(
    api: Api<'_>,
    account_id: &str,
    code: &str,
    grant: &str,
) -> Result<Activated, ApiError> {
    let request = TotpActivateRequest {
        code: code.to_owned(),
        grant: grant.to_owned(),
    };
    let call = Call::post("/v1/2fa/totp/activate").json(&request);
    api.json(account_id, call).await
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct SessionOnly {
    pub session: Rotated,
}

pub async fn totp_disable(api: Api<'_>, account_id: &str) -> Result<SessionOnly, ApiError> {
    api.json(account_id, Call::post("/v1/2fa/totp/disable"))
        .await
}

pub async fn delete_credential(
    api: Api<'_>,
    account_id: &str,
    id: &str,
) -> Result<SessionOnly, ApiError> {
    let path = format!("/v1/2fa/webauthn/credentials/{}/delete", segment(id));
    api.json(account_id, Call::post(path)).await
}

#[derive(Serialize)]
struct RenameRequest<'a> {
    name: &'a str,
}

pub async fn rename_credential(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    name: &str,
) -> Result<(), ApiError> {
    let path = format!("/v1/2fa/webauthn/credentials/{}/rename", segment(id));
    api.empty(account_id, Call::post(path).json(&RenameRequest { name }))
        .await
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Regenerated {
    pub session: Rotated,
    #[serde(default)]
    pub backup_codes: Option<Vec<String>>,
}

pub async fn regenerate_backup_codes(
    api: Api<'_>,
    account_id: &str,
) -> Result<Regenerated, ApiError> {
    api.json(account_id, Call::post("/v1/2fa/backup-codes/regenerate"))
        .await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registration {
    pub registration_id: String,
    pub public_key: Value,
}

pub async fn webauthn_init(
    api: Api<'_>,
    account_id: &str,
    grant: &str,
) -> Result<Registration, ApiError> {
    let call = Call::post("/v1/2fa/webauthn/init").json(&GrantRequest { grant });
    api.json(account_id, call).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebauthnActivateRequest<'a> {
    registration_id: &'a str,
    credential: &'a Value,
    name: &'a str,
    grant: &'a str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebauthnActivated {
    pub session: Rotated,
    #[serde(default)]
    pub backup_codes: Option<Vec<String>>,
}

impl Drop for WebauthnActivated {
    fn drop(&mut self) {
        if let Some(codes) = self.backup_codes.as_mut() {
            codes.iter_mut().for_each(Zeroize::zeroize);
        }
    }
}

pub async fn webauthn_activate(
    api: Api<'_>,
    account_id: &str,
    registration_id: &str,
    credential: &Value,
    name: &str,
    grant: &str,
) -> Result<WebauthnActivated, ApiError> {
    let request = WebauthnActivateRequest {
        registration_id,
        credential,
        name,
        grant,
    };
    let call = Call::post("/v1/2fa/webauthn/activate").json(&request);
    api.json(account_id, call).await
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofChallenge {
    pub registration_id: String,
    pub public_key: Value,
}

pub async fn webauthn_proof_init(
    api: Api<'_>,
    account_id: &str,
) -> Result<ProofChallenge, ApiError> {
    let call = Call::post("/v1/2fa/proof/webauthn/init").without_reauth();
    api.json(account_id, call).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingRequest<'a> {
    pending_token: &'a str,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionOptions {
    pub public_key: Value,
}

pub async fn webauthn_login_init(
    api: Api<'_>,
    pending_token: &str,
) -> Result<AssertionOptions, ApiError> {
    let call = Call::post("/v1/auth/2fa/webauthn/init").json(&PendingRequest { pending_token });
    api.public(call).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebauthnVerifyRequest<'a> {
    pending_token: &'a str,
    credential: &'a Value,
    enroll_persistent_session: bool,
}

pub async fn webauthn_login_verify<T: serde::de::DeserializeOwned>(
    api: Api<'_>,
    holder: Option<&str>,
    pending_token: &str,
    credential: &Value,
    remember: bool,
) -> Result<T, ApiError> {
    let request = WebauthnVerifyRequest {
        pending_token,
        credential,
        enroll_persistent_session: remember,
    };
    let call = Call::post("/v1/auth/2fa/webauthn/verify").json(&request);
    let call = match holder {
        Some(account_id) => call.holder(account_id),
        None => call,
    };
    api.public(call).await
}

fn segment(id: &str) -> String {
    url::form_urlencoded::byte_serialize(id.as_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_the_server_shape() {
        let status: Status = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "totp": {"active": true, "createdAt": "2026-11-01T10:00:00Z"},
            "webauthnCredentials": [{
                "id": "c1", "name": "Mac, Touch ID", "kind": "platform",
                "createdAt": "2026-11-02T10:00:00Z", "userVerified": false
            }],
            "backupCodes": {"remaining": 9, "outdated": true}
        }))
        .unwrap();
        assert!(status.totp_active());
        assert_eq!(status.factor_count(), 2);
        assert_eq!(
            status.webauthn_credentials[0].kind,
            CredentialKind::Platform
        );
        assert_eq!(status.webauthn_credentials[0].user_verified, Some(false));
        assert!(status.backup_codes.unwrap().outdated);
    }

    #[test]
    fn the_totp_secret_comes_from_the_otpauth_url() {
        let setup = TotpSetup {
            otpauth_url:
                "otpauth://totp/Thelemail:ora%40temail.org?secret=JBSWY3DPEHPK3PXP&issuer=Thelemail"
                    .into(),
            qr_png_base64: String::new(),
        };
        assert_eq!(setup.secret().unwrap().as_str(), "JBSWY3DPEHPK3PXP");
    }

    #[test]
    fn a_backup_code_proof_is_trimmed() {
        assert_eq!(
            serde_json::to_value(Proof::backup("  ABCD-EFGH \n")).unwrap(),
            serde_json::json!({"method": "backupCode", "code": "ABCD-EFGH"})
        );
        assert_eq!(
            serde_json::to_value(Proof::totp("123456")).unwrap(),
            serde_json::json!({"method": "totp", "code": "123456"})
        );
    }

    #[test]
    fn proofs_serialize_like_the_web() {
        assert_eq!(
            serde_json::to_value(Proof::backup(" ab12-cd34 ")).unwrap(),
            serde_json::json!({"method": "backupCode", "code": "ab12-cd34"})
        );
        assert_eq!(
            serde_json::to_value(Proof::webauthn("r1", serde_json::json!({"id": "x"}))).unwrap(),
            serde_json::json!({"method": "webauthn", "proofToken": "r1", "credential": {"id": "x"}})
        );
    }
}
