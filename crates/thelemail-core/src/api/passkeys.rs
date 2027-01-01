use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thelemail_keystore::StagedPasskey;
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::credential_migrations::{Migration, Started, TargetProof};
use super::session::Rotated;
use super::twofactor::{EnrollAction, Grant};
use super::wire::segment;
use super::{Api, ApiError, Call, TokenType};

const MIGRATIONS: &str = "/v1/auth/migrations";
const GRANT_HEADER: &str = "X-Migration-Grant";
pub const MAX_PASSKEYS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Passkey {
    pub passkey_id: String,
    pub name: String,
    #[serde(default)]
    pub synced: bool,
    pub created_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Passkeys {
    pub available: bool,
    pub passkeys: Vec<Passkey>,
}

impl Passkeys {
    pub fn is_full(&self) -> bool {
        self.passkeys.len() >= MAX_PASSKEYS
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub challenge_id: String,
    pub public_key: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub challenge_id: String,
    pub credential: Value,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct PasskeyGrant {
    pub access_token: String,
    #[serde(default)]
    #[zeroize(skip)]
    pub token_type: TokenType,
    pub expires_in_seconds: u64,
    pub account_id: String,
    #[serde(default)]
    pub csrf_token: Option<String>,
    pub encrypted_private_key: String,
    pub descriptor: String,
    pub wrapper: String,
    pub master_key_id: String,
    #[serde(default)]
    pub server_half: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnrolmentStarted {
    pub started: Started,
    pub slot_id: String,
    pub rp_id: String,
    pub prf_input: String,
    pub public_key: Value,
}

impl EnrolmentStarted {
    pub fn source(&self) -> Value {
        let mut source = self.started.source();
        source["slotId"] = json!(self.slot_id);
        source["rpId"] = json!(self.rp_id);
        source
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Registered {
    pub webauthn_credential_id: String,
    pub public_key_hash: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    public_key: Value,
}

#[derive(Deserialize)]
struct StagedState {
    descriptor: Option<String>,
    staged: StagedPasskey,
}

#[derive(Deserialize)]
struct Availability {
    available: bool,
}

fn at(migration_id: &str, step: &str) -> String {
    format!("{MIGRATIONS}/{}/passkey/{step}", segment(migration_id))
}

pub async fn available(api: Api<'_>) -> Result<bool, ApiError> {
    let status: Availability = api.public(Call::get("/v1/auth/passkey/status")).await?;
    Ok(status.available)
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<Passkeys, ApiError> {
    api.json(account_id, Call::get("/v1/auth/passkeys").without_reauth())
        .await
}

pub async fn login_init(api: Api<'_>) -> Result<Challenge, ApiError> {
    api.public(Call::post("/v1/auth/passkey/init")).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoginRequest<'a> {
    #[serde(flatten)]
    answer: &'a Answer,
    enroll_persistent_session: bool,
}

pub async fn login_complete(
    api: Api<'_>,
    account_id: &str,
    answer: &Answer,
    remember: bool,
) -> Result<PasskeyGrant, ApiError> {
    let request = LoginRequest {
        answer,
        enroll_persistent_session: remember,
    };
    let call = Call::post("/v1/auth/passkey/complete")
        .json(&request)
        .holder(account_id);
    api.public(call).await
}

pub async fn step_up_init(api: Api<'_>, account_id: &str) -> Result<Challenge, ApiError> {
    let call = Call::post("/v1/auth/step-up/passkey/init").without_reauth();
    api.json(account_id, call).await
}

pub async fn step_up_confirm(
    api: Api<'_>,
    account_id: &str,
    answer: &Answer,
) -> Result<Rotated, ApiError> {
    let call = Call::post("/v1/auth/step-up/opaque/confirm")
        .json(&json!({ "passkey": answer }))
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

pub async fn enroll_confirm(
    api: Api<'_>,
    account_id: &str,
    action: EnrollAction,
    answer: &Answer,
) -> Result<Grant, ApiError> {
    let call = Call::post("/v1/2fa/step-up/opaque/confirm")
        .json(&json!({ "action": action, "passkey": answer }))
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

pub async fn start_enrolment(
    api: Api<'_>,
    account_id: &str,
    operation_id: &str,
) -> Result<EnrolmentStarted, ApiError> {
    let call = Call::post(format!("{MIGRATIONS}/passkey-enrolment"))
        .json(&json!({ "operationId": operation_id }));
    api.json(account_id, call).await
}

pub async fn start_removal(
    api: Api<'_>,
    account_id: &str,
    operation_id: &str,
    passkey_id: &str,
) -> Result<Started, ApiError> {
    let call = Call::post(format!("{MIGRATIONS}/passkey-removal"))
        .json(&json!({ "operationId": operation_id, "passkeyId": passkey_id }));
    api.json(account_id, call).await
}

pub async fn register(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    name: &str,
    credential: &Value,
) -> Result<Registered, ApiError> {
    let body = json!({ "grantToken": grant, "name": name, "credential": credential });
    api.public(Call::post(at(migration_id, "registration")).json(&body))
        .await
}

pub async fn stage(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    staged: &StagedPasskey,
) -> Result<Migration, ApiError> {
    let mut staged = staged.clone();
    staged.descriptor = None;
    let body = json!({ "grantToken": grant, "staged": staged });
    api.public(Call::post(at(migration_id, "stage")).json(&body))
        .await
}

pub async fn target_init(api: Api<'_>, migration_id: &str, grant: &str) -> Result<Value, ApiError> {
    let body = json!({ "grantToken": grant });
    let target: Target = api
        .public(Call::post(at(migration_id, "target/init")).json(&body))
        .await?;
    Ok(target.public_key)
}

pub async fn target_complete(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    credential: &Value,
) -> Result<TargetProof, ApiError> {
    let body = json!({ "grantToken": grant, "credential": credential });
    api.public(Call::post(at(migration_id, "target/complete")).json(&body))
        .await
}

pub async fn staged_state(
    api: Api<'_>,
    migration_id: &str,
    target_grant: &str,
) -> Result<StagedPasskey, ApiError> {
    let call = Call::get(at(migration_id, "staged-state")).header(GRANT_HEADER, target_grant);
    let state: StagedState = api.public(call).await?;
    Ok(StagedPasskey {
        descriptor: state.descriptor,
        ..state.staged
    })
}
