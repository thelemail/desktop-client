use serde::Deserialize;
use zeroize::Zeroizing;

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
