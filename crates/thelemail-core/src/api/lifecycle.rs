use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

pub async fn mark_expiry_shown(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::post("/v1/lifecycle/expiry-shown"))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEmail {
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub verified_at: Option<String>,
}

#[derive(Serialize)]
struct NotificationEmailRequest<'a> {
    email: &'a str,
}

pub async fn notification_email(
    api: Api<'_>,
    account_id: &str,
) -> Result<NotificationEmail, ApiError> {
    api.json(account_id, Call::get("/v1/me/notification-email"))
        .await
}

pub async fn set_notification_email(
    api: Api<'_>,
    account_id: &str,
    email: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::put("/v1/me/notification-email").json(&NotificationEmailRequest { email }),
    )
    .await
}
