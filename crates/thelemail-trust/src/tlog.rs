use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Family, TrustError, call};

pub const INDEX_UNAVAILABLE: &str = "tlog_index_unavailable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub tree_size: u64,
    pub root_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tile {
    pub path: String,
    pub full_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Op {
    #[default]
    Open,
    Plan,
    Apply,
    Check,
    Absent,
    Head,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub op: Op,
    pub path: String,
    pub now_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<State>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bundles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tlog_proof: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vrf_proof: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub statement: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Response {
    pub code: String,
    pub detail: Option<String>,
    pub origin: Option<String>,
    pub tree_size: Option<u64>,
    pub root_hash: Option<String>,
    pub leaf_index: Option<u64>,
    pub valid_witness_count: u64,
    pub witness_threshold: u64,
    pub cosignature_timestamp: Option<u64>,
    pub trust_reset: bool,
    pub records_needed: bool,
    pub tiles: Vec<Tile>,
    pub state: Option<State>,
}

impl Response {
    pub fn ok(&self) -> bool {
        self.code.is_empty()
    }

    pub fn unavailable(detail: impl std::fmt::Display) -> Self {
        Self {
            code: INDEX_UNAVAILABLE.to_owned(),
            detail: Some(detail.to_string()),
            ..Self::default()
        }
    }
}

pub fn run(request: &Request) -> Result<Response, TrustError> {
    call(Family::Tlog, request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_before_the_index_is_open_is_unavailable() {
        let out = run(&Request {
            op: Op::Check,
            path: "never-opened".to_owned(),
            label: Some("nora@thelemail.test".to_owned()),
            ..Request::default()
        })
        .expect("tlog");
        assert_eq!(out.code, INDEX_UNAVAILABLE);
        assert!(!out.ok());
        assert_eq!(out.origin, None);
    }
}
