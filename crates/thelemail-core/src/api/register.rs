use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::billing::PlanCode;
use super::{Api, ApiError, Call};

const SIGNUP_SESSION: &str = "X-Signup-Session";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlatformDomains {
    pub domains: Vec<String>,
    #[serde(default)]
    pub hosted: Vec<String>,
    #[serde(default)]
    pub default: Option<String>,
}

impl PlatformDomains {
    pub fn signup(&self) -> Option<String> {
        let domains: Vec<String> = self
            .domains
            .iter()
            .map(|d| d.trim().to_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        self.default
            .as_deref()
            .map(|d| d.trim().to_lowercase())
            .filter(|d| domains.contains(d))
            .or_else(|| domains.first().cloned())
    }

    pub fn all(&self) -> Vec<String> {
        self.domains
            .iter()
            .map(|d| d.trim().to_lowercase())
            .filter(|d| !d.is_empty())
            .collect()
    }
}

#[derive(Deserialize)]
struct Availability {
    available: bool,
}

#[derive(Serialize)]
struct ChallengeRequest<'a> {
    email: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InitRequest<'a> {
    email: &'a str,
    registration_request: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    proof: Option<&'a str>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistrationInit {
    pub registration_id: String,
    pub account_id: String,
    pub registration_response: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterRequest<'a> {
    pub email: &'a str,
    pub full_name: &'a str,
    pub registration_id: &'a str,
    pub opaque_record: &'a str,
    pub wrapped_master_key: &'a str,
    pub master_key_id: &'a str,
    pub opaque_params_version: i64,
    pub public_key: &'a str,
    pub encrypted_private_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<&'a PlanCode>,
    pub source: &'a str,
}

pub async fn platform_domains(api: Api<'_>) -> Result<PlatformDomains, ApiError> {
    api.public(Call::get("/v1/auth/platform-domains")).await
}

pub async fn address_available(
    api: Api<'_>,
    local_part: &str,
    session: Option<&str>,
) -> Result<bool, ApiError> {
    let path = format!(
        "/v1/auth/address-available?localPart={}",
        url::form_urlencoded::byte_serialize(local_part.as_bytes()).collect::<String>()
    );
    let call = match session {
        Some(session) => Call::get(path).header(SIGNUP_SESSION, session),
        None => Call::get(path),
    };
    let reply: Availability = api.public(call).await?;
    Ok(reply.available)
}

pub async fn registration_challenge(api: Api<'_>, email: &str) -> Result<Value, ApiError> {
    api.public(Call::post("/v1/auth/registration/challenge").json(&ChallengeRequest { email }))
        .await
}

pub async fn registration_init(
    api: Api<'_>,
    email: &str,
    registration_request: &str,
    proof: Option<&str>,
) -> Result<RegistrationInit, ApiError> {
    api.public(Call::post("/v1/auth/registration/init").json(&InitRequest {
        email,
        registration_request,
        proof,
    }))
    .await
}

pub async fn register(
    api: Api<'_>,
    request: &RegisterRequest<'_>,
    session: &str,
) -> Result<(), ApiError> {
    api.public_empty(
        Call::post("/v1/auth/register")
            .json(request)
            .header(SIGNUP_SESSION, session),
    )
    .await
}
