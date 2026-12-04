use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalKeyTrust {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub algorithm: String,
    #[serde(default)]
    pub armored_key: String,
    #[serde(default)]
    pub source: String,
    pub status: String,
    #[serde(default)]
    pub first_seen_at: String,
    #[serde(default)]
    pub previous_fingerprint: Option<String>,
    #[serde(default)]
    pub previous_first_seen_at: Option<String>,
}

#[derive(Serialize)]
struct LookupBody<'a> {
    email: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AcceptBody<'a> {
    address: &'a str,
    key_fingerprint: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportBody<'a> {
    address: &'a str,
    armored_key: &'a str,
}

pub async fn import(
    api: Api<'_>,
    account_id: &str,
    address: &str,
    armored_key: &str,
) -> Result<ExternalKeyTrust, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/external-keys").json(&ImportBody {
            address,
            armored_key,
        }),
    )
    .await
}

pub async fn lookup(
    api: Api<'_>,
    account_id: &str,
    email: &str,
) -> Result<ExternalKeyTrust, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/external-keys/lookup").json(&LookupBody { email }),
    )
    .await
}

pub async fn accept(
    api: Api<'_>,
    account_id: &str,
    address: &str,
    key_fingerprint_b64: &str,
) -> Result<ExternalKeyTrust, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/external-keys/accept").json(&AcceptBody {
            address,
            key_fingerprint: key_fingerprint_b64,
        }),
    )
    .await
}
