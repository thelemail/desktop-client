use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Family, TrustError, call};

pub const MALFORMED: &str = "policy_malformed";
pub const UNAVAILABLE: &str = "policy_unavailable";
pub const TRUST_RESET: &str = "policy_trust_reset_required";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Marks {
    pub root: i64,
    pub timestamp: i64,
    pub snapshot: i64,
    pub targets: i64,
    pub policy_version: i64,
    pub policy_hash: String,
    pub signed_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Current,
    KeysPaused,
    SendsPaused,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub domain: String,
    pub level: Level,
    pub key_changes_allowed: bool,
    pub sends_allowed: bool,
    pub marks: Marks,
    pub directory_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    pub path: String,
    pub max_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Progress {
    pub next: Option<Wanted>,
    pub status: Option<Status>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("{code}: {detail}")]
    Policy { code: String, detail: String },
    #[error("{0}")]
    Bridge(String),
}

impl Failure {
    pub fn code(&self) -> &str {
        match self {
            Self::Policy { code, .. } => code,
            Self::Bridge(_) => "",
        }
    }
}

impl From<TrustError> for Failure {
    fn from(err: TrustError) -> Self {
        Self::Bridge(err.message().to_owned())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opening {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marks: Option<Marks>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub domain: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    pub now_unix: i64,
}

#[derive(Serialize)]
struct Request<B: Serialize> {
    op: &'static str,
    #[serde(flatten)]
    body: B,
}

#[derive(Deserialize)]
struct Refused {
    code: String,
    #[serde(default)]
    detail: String,
}

fn ask<T: DeserializeOwned>(op: &'static str, body: impl Serialize) -> Result<T, Failure> {
    let answer: Value = call(Family::Policy, &Request { op, body })?;
    if answer.get("code").is_some() {
        let refused: Refused =
            serde_json::from_value(answer).map_err(|_| Failure::from(TrustError::Response))?;
        return Err(Failure::Policy {
            code: refused.code,
            detail: refused.detail,
        });
    }
    serde_json::from_value(answer).map_err(|_| Failure::from(TrustError::Response))
}

pub fn open(opening: &Opening) -> Result<Status, Failure> {
    ask("open", opening)
}

pub fn reset(opening: &Opening) -> Result<Status, Failure> {
    ask("reset", opening)
}

pub fn status() -> Result<Status, Failure> {
    ask("status", json!({}))
}

pub fn begin() -> Result<Progress, Failure> {
    ask("begin", json!({}))
}

pub fn receive(path: &str, body: &[u8]) -> Result<Progress, Failure> {
    ask(
        "receive",
        json!({"path": path, "body": STANDARD.encode(body)}),
    )
}

pub fn not_found(path: &str) -> Result<Progress, Failure> {
    ask("notFound", json!({"path": path}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_store_that_is_not_open_is_unavailable() {
        let refused = status().expect_err("nothing is open");
        assert_eq!(refused.code(), UNAVAILABLE);
    }
}
