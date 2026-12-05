use serde::{Deserialize, Serialize};

use super::lifecycle::{ConfirmRequest, Confirmation};
use super::wire::segment;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardingMode {
    Encrypted,
    Plain,
}

impl ForwardingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            ForwardingMode::Encrypted => "encrypted",
            ForwardingMode::Plain => "plain",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardingState {
    PendingVerification,
    Active,
    Paused,
    Revoked,
    #[serde(other)]
    Unknown,
}

impl ForwardingState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ForwardingState::PendingVerification => "pending_verification",
            ForwardingState::Active => "active",
            ForwardingState::Paused => "paused",
            ForwardingState::Revoked => "revoked",
            ForwardingState::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForwardDelivery {
    pub id: String,
    #[serde(default)]
    pub source: String,
    pub status: String,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadDelegation {
    pub id: String,
    #[serde(default)]
    pub address_id: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub destination: String,
    pub mode: ForwardingMode,
    pub state: ForwardingState,
    #[serde(default)]
    pub encryption_key_fingerprint: Option<String>,
    #[serde(default)]
    pub key_algorithm: Option<String>,
    #[serde(default)]
    pub public_key_armored: Option<String>,
    #[serde(default)]
    pub not_before: String,
    #[serde(default)]
    pub destination_verified_at: Option<String>,
    #[serde(default)]
    pub paused_at: Option<String>,
    #[serde(default)]
    pub revoked_at: Option<String>,
    #[serde(default)]
    pub replaces_id: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub recent: Vec<ForwardDelivery>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewReadDelegation {
    pub label: String,
    pub mode: ForwardingMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key_armored: Option<String>,
    pub destination: String,
    pub authorization: String,
    pub authorization_signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RotateReadDelegation {
    pub public_key_armored: String,
    pub authorization: String,
    pub authorization_signature: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    #[serde(default)]
    read_delegations: Vec<ReadDelegation>,
}

fn path(address_id: &str) -> String {
    format!("/v1/me/addresses/{}/read-delegations", segment(address_id))
}

fn item(address_id: &str, id: &str, action: &str) -> String {
    let base = format!("{}/{}", path(address_id), segment(id));
    if action.is_empty() {
        base
    } else {
        format!("{base}/{action}")
    }
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
) -> Result<Vec<ReadDelegation>, ApiError> {
    let list: List = api.json(account_id, Call::get(path(address_id))).await?;
    Ok(list.read_delegations)
}

pub async fn create(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    input: &NewReadDelegation,
) -> Result<ReadDelegation, ApiError> {
    api.json(account_id, Call::post(path(address_id)).json(input))
        .await
}

pub async fn rotate(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    id: &str,
    input: &RotateReadDelegation,
) -> Result<ReadDelegation, ApiError> {
    api.json(
        account_id,
        Call::post(item(address_id, id, "rotate")).json(input),
    )
    .await
}

pub async fn pause(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<ReadDelegation, ApiError> {
    api.json(account_id, Call::post(item(address_id, id, "pause")))
        .await
}

pub async fn resume(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<ReadDelegation, ApiError> {
    api.json(account_id, Call::post(item(address_id, id, "resume")))
        .await
}

pub async fn revoke(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<ReadDelegation, ApiError> {
    api.json(account_id, Call::delete(item(address_id, id, "")))
        .await
}

pub async fn resend_confirmation(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    id: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::post(item(address_id, id, "resend-confirmation")),
    )
    .await
}

pub async fn confirm(api: Api<'_>, token: &str) -> Result<Confirmation, ApiError> {
    api.public(Call::post("/v1/forwarding/confirm").json(&ConfirmRequest { token }))
        .await
}
