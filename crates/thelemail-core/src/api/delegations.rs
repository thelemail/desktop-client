use serde::{Deserialize, Serialize};

pub use super::directory::SigningDelegation;
use super::wire::segment;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSigningDelegation {
    pub label: String,
    pub public_key_armored: String,
    pub revoked_public_key_armored: String,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    delegations: Vec<SigningDelegation>,
}

fn path(address_id: &str) -> String {
    format!("/v1/me/addresses/{}/delegations", segment(address_id))
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
) -> Result<Vec<SigningDelegation>, ApiError> {
    let list: List = api.json(account_id, Call::get(path(address_id))).await?;
    Ok(list.delegations)
}

pub async fn create(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    input: &NewSigningDelegation,
) -> Result<SigningDelegation, ApiError> {
    api.json(account_id, Call::post(path(address_id)).json(input))
        .await
}

pub async fn revoke(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    delegation_id: &str,
) -> Result<SigningDelegation, ApiError> {
    let path = format!("{}/{}", path(address_id), segment(delegation_id));
    api.json(account_id, Call::delete(path)).await
}
