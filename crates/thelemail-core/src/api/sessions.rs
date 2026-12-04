use serde::Deserialize;

use super::wire::wire_enum;
use super::{Api, ApiError, Call};

wire_enum!(Client {
    Web => "web",
    Mobile => "mobile",
    Desktop => "desktop",
    Migrator => "migrator",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub client: Client,
    pub created_at: String,
    #[serde(default)]
    pub last_used_at: Option<String>,
    #[serde(default)]
    pub current: bool,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub below_minimum_version: Option<bool>,
}

impl Session {
    pub fn seen_at(&self) -> &str {
        self.last_used_at.as_deref().unwrap_or(&self.created_at)
    }
}

#[derive(Deserialize)]
struct List {
    sessions: Vec<Session>,
}

pub fn ordered(mut sessions: Vec<Session>) -> Vec<Session> {
    sessions.sort_by(|a, b| {
        b.current
            .cmp(&a.current)
            .then_with(|| b.seen_at().cmp(a.seen_at()))
    });
    sessions
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<Vec<Session>, ApiError> {
    let list: List = api.json(account_id, Call::get("/v1/auth/sessions")).await?;
    Ok(ordered(list.sessions))
}

pub async fn revoke(api: Api<'_>, account_id: &str, session_id: &str) -> Result<(), ApiError> {
    let id: String = url::form_urlencoded::byte_serialize(session_id.as_bytes()).collect();
    api.empty(account_id, Call::delete(format!("/v1/auth/sessions/{id}")))
        .await
}

pub async fn revoke_others(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::post("/v1/auth/sessions/revoke-others"))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, current: bool, last: Option<&str>) -> Session {
        Session {
            id: id.into(),
            client: Client::Web,
            created_at: "2026-11-01T00:00:00Z".into(),
            last_used_at: last.map(Into::into),
            current,
            app: None,
            version: None,
            below_minimum_version: None,
        }
    }

    #[test]
    fn the_current_session_comes_first_then_the_most_recent() {
        let out = ordered(vec![
            session("old", false, None),
            session("new", false, Some("2026-12-01T00:00:00Z")),
            session("me", true, None),
        ]);
        let ids: Vec<&str> = out.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["me", "new", "old"]);
    }
}
