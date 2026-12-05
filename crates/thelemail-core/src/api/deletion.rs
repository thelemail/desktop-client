use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

use super::twofactor::Proof;
use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    pub challenge_id: String,
    pub ke2: String,
}

#[derive(Serialize)]
struct InitRequest<'a> {
    ke1: &'a str,
}

#[derive(Serialize, Zeroize, ZeroizeOnDrop)]
#[serde(rename_all = "camelCase")]
struct ConfirmRequest<'a> {
    challenge_id: String,
    ke3: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[zeroize(skip)]
    proof: Option<&'a Proof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scheduled {
    pub requested_at: String,
    pub purge_at: String,
}

pub async fn opaque_init(api: Api<'_>, account_id: &str, ke1: &str) -> Result<Challenge, ApiError> {
    let call = Call::post("/v1/me/deletion/opaque/init")
        .json(&InitRequest { ke1 })
        .without_reauth();
    api.json(account_id, call).await
}

pub async fn opaque_confirm(
    api: Api<'_>,
    account_id: &str,
    challenge_id: &str,
    ke3: &str,
    proof: Option<&Proof>,
) -> Result<Scheduled, ApiError> {
    let request = ConfirmRequest {
        challenge_id: challenge_id.to_owned(),
        ke3: ke3.to_owned(),
        proof,
    };
    let call = Call::post("/v1/me/deletion/opaque/confirm")
        .json(&request)
        .credential_check()
        .without_reauth();
    api.json(account_id, call).await
}

pub async fn cancel(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete("/v1/me/deletion")).await
}
