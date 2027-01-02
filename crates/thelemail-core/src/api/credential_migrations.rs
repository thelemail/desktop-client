use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thelemail_keystore::{AccountKeyList, CredentialProof, StagedCredential};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::aliases::AliasKeyGrant;
use super::session::{CodeKind, TwoFactorPending};
use super::wire::{segment, wire_enum};
use super::{Api, ApiError, Call};

const BASE: &str = "/v1/auth/migrations";
const GRANT_HEADER: &str = "X-Migration-Grant";

wire_enum!(MigrationKind {
    SrpToOpaque => "srp_to_opaque",
    Reregister => "opaque_reregister",
    PasswordChange => "password_change",
    RecoveryEnroll => "recovery_enroll",
    RecoveryReset => "recovery_reset",
    PasskeyEnroll => "passkey_enroll",
    PasskeyRemove => "passkey_remove",
});

wire_enum!(MigrationState {
    Open => "open",
    Staged => "staged",
    Proven => "proven",
    Activating => "activating",
    Active => "active",
    Abandoned => "abandoned",
});

#[derive(Debug, Clone, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOffer {
    #[zeroize(skip)]
    pub kind: MigrationKind,
    pub grant: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Migration {
    pub migration_id: String,
    pub kind: MigrationKind,
    pub state: MigrationState,
    #[serde(default)]
    pub close_reason: Option<String>,
}

#[derive(Debug, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct Started {
    #[zeroize(skip)]
    pub migration: Value,
    #[zeroize(skip)]
    pub source_record_hash: String,
    #[serde(default)]
    #[zeroize(skip)]
    pub source_wrapper_hash: Option<String>,
    #[serde(default)]
    #[zeroize(skip)]
    pub removed_record_hash: Option<String>,
    #[serde(default)]
    #[zeroize(skip)]
    pub removed_wrapper_hash: Option<String>,
    #[serde(default)]
    #[zeroize(skip)]
    pub removed_kit_id: Option<String>,
    #[serde(default)]
    #[zeroize(skip)]
    pub removed_passkeys: Vec<Value>,
    #[zeroize(skip)]
    pub head_required: bool,
    pub migration_grant: String,
}

impl Started {
    pub fn source(&self) -> Value {
        let mut source = self.migration.clone();
        source["sourceRecordHash"] = json!(self.source_record_hash);
        source["sourceWrapperHash"] = json!(self.source_wrapper_hash);
        source["removedRecordHash"] = json!(self.removed_record_hash);
        source["removedWrapperHash"] = json!(self.removed_wrapper_hash);
        source["removedKitId"] = json!(self.removed_kit_id);
        source["removedPasskeys"] = json!(self.removed_passkeys);
        source
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Registration {
    registration_response: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInit {
    pub challenge_id: String,
    pub ke2: String,
}

#[derive(Debug, Clone, Deserialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
pub struct TargetProof {
    pub migration_id: String,
    pub grant: String,
    pub challenge: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetLogin {
    #[serde(default)]
    pub two_factor: Option<TwoFactorPending>,
    #[serde(default)]
    pub target_proof: Option<TargetProof>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    pub state: Value,
    #[serde(default)]
    pub pq_state: Option<Value>,
    pub keys: AccountKeyList,
    pub alias_keys: Vec<AliasKeyGrant>,
    #[serde(default)]
    pub sources: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct StagedState {
    staged: StagedCredential,
}

fn at(migration_id: &str, step: &str) -> String {
    format!("{BASE}/{}{step}", segment(migration_id))
}

pub async fn start(
    api: Api<'_>,
    account_id: &str,
    operation_id: &str,
) -> Result<Started, ApiError> {
    let call = Call::post(BASE)
        .json(&json!({ "operationId": operation_id }))
        .without_reauth();
    api.json(account_id, call).await
}

pub async fn start_from_login(
    api: Api<'_>,
    offer: &MigrationOffer,
    operation_id: &str,
) -> Result<Started, ApiError> {
    let body = json!({ "grantToken": offer.grant, "operationId": operation_id });
    api.public(Call::post(format!("{BASE}/from-login")).json(&body))
        .await
}

pub async fn start_recovery_enrolment(
    api: Api<'_>,
    account_id: &str,
    operation_id: &str,
    kit_id: &str,
) -> Result<Started, ApiError> {
    let body = json!({ "operationId": operation_id, "kitId": kit_id });
    let call = Call::post(format!("{BASE}/recovery-enrolment")).json(&body);
    api.json(account_id, call).await
}

pub async fn start_from_recovery(
    api: Api<'_>,
    reset_token: &str,
    operation_id: &str,
) -> Result<Started, ApiError> {
    let body = json!({
        "resetToken": reset_token,
        "operationId": operation_id,
        "removesPasskeys": true,
    });
    api.public(Call::post(format!("{BASE}/from-recovery")).json(&body))
        .await
}

pub async fn account_state(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
) -> Result<AccountState, ApiError> {
    let call = Call::get(at(migration_id, "/account-state")).header(GRANT_HEADER, grant);
    api.public(call).await
}

pub async fn register(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    registration_request: &str,
) -> Result<String, ApiError> {
    let body = json!({ "grantToken": grant, "registrationRequest": registration_request });
    let response: Registration = api
        .public(Call::post(at(migration_id, "/registration")).json(&body))
        .await?;
    Ok(response.registration_response)
}

pub async fn stage(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    staged: &StagedCredential,
) -> Result<Migration, ApiError> {
    let body = json!({ "grantToken": grant, "staged": staged });
    api.public(Call::post(at(migration_id, "/stage")).json(&body))
        .await
}

pub async fn target_init(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    ke1: &str,
) -> Result<TargetInit, ApiError> {
    let body = json!({ "migrationId": migration_id, "grantToken": grant, "ke1": ke1 });
    api.public(Call::post(format!("{BASE}/target/init")).json(&body))
        .await
}

pub async fn target_complete(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
    challenge_id: &str,
    ke3: &str,
) -> Result<TargetLogin, ApiError> {
    let body = json!({
        "migrationId": migration_id,
        "grantToken": grant,
        "challengeId": challenge_id,
        "ke3": ke3,
    });
    api.public(Call::post(format!("{BASE}/target/complete")).json(&body))
        .await
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct CodeRequest<'a> {
    #[zeroize(skip)]
    pending_token: &'a str,
    code: String,
}

pub async fn target_verify_code(
    api: Api<'_>,
    kind: CodeKind,
    pending_token: &str,
    code: &str,
) -> Result<TargetLogin, ApiError> {
    let path = match kind {
        CodeKind::Totp => "/v1/auth/2fa/totp/verify",
        CodeKind::Backup => "/v1/auth/2fa/backup-code/verify",
    };
    let request = CodeRequest {
        pending_token,
        code: code.trim().to_owned(),
    };
    api.public(Call::post(path).json(&request)).await
}

pub async fn staged_state(
    api: Api<'_>,
    migration_id: &str,
    target_grant: &str,
) -> Result<StagedCredential, ApiError> {
    let call = Call::get(at(migration_id, "/staged-state")).header(GRANT_HEADER, target_grant);
    let state: StagedState = api.public(call).await?;
    Ok(state.staged)
}

pub async fn prove(
    api: Api<'_>,
    migration_id: &str,
    target_grant: &str,
    proved: &CredentialProof,
) -> Result<Migration, ApiError> {
    let body = json!({
        "grantToken": target_grant,
        "proof": proved.proof,
        "signature": proved.signature,
    });
    api.public(Call::post(at(migration_id, "/prove")).json(&body))
        .await
}

pub async fn activate(
    api: Api<'_>,
    migration_id: &str,
    grant: &str,
) -> Result<Migration, ApiError> {
    let body = json!({ "grantToken": grant });
    api.public(Call::post(at(migration_id, "/activate")).json(&body))
        .await
}

pub async fn status(
    api: Api<'_>,
    account_id: &str,
    migration_id: &str,
) -> Result<Migration, ApiError> {
    api.json(account_id, Call::get(at(migration_id, ""))).await
}

pub async fn cancel(
    api: Api<'_>,
    account_id: &str,
    migration_id: &str,
) -> Result<Migration, ApiError> {
    let call = Call::post(at(migration_id, "/cancel")).without_reauth();
    api.json(account_id, call).await
}
