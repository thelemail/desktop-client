use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Family, TrustError, call_bare};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub tree_size: u64,
    pub root_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Consistency {
    pub from_size: u64,
    pub to_size: u64,
    pub hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request<'a> {
    pub address: &'a str,
    pub statement: &'a str,
    pub tlog_proof: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<&'a State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consistency: Option<&'a Consistency>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now_unix: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Response {
    pub code: String,
    pub detail: Option<String>,
    pub tree_size: Option<u64>,
    pub root_hash: Option<String>,
    pub origin: Option<String>,
    pub leaf_index: Option<u64>,
    pub valid_witness_count: u64,
    pub witness_threshold: u64,
    pub cosignature_timestamp: Option<u64>,
    pub state_advance: bool,
}

impl Response {
    pub fn ok(&self) -> bool {
        self.code.is_empty()
    }
}

pub const CHECKPOINT_BEHIND: &str = "tlog_checkpoint_behind";
pub const PROOF_MALFORMED: &str = "tlog_proof_malformed";

pub fn verify(request: &Request<'_>) -> Result<Response, TrustError> {
    call_bare(Family::Tlog, request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_proof_is_reported_without_details() {
        let out = verify(&Request {
            address: "nora@thelemail.test",
            statement: "{}",
            tlog_proof: "",
            previous: None,
            consistency: None,
            policy: None,
            now_unix: None,
        })
        .expect("tlog");
        assert_eq!(out.code, "tlog_proof_missing");
        assert_eq!(out.tree_size, None);
        assert_eq!(out.origin, None);
        assert!(!out.state_advance);
    }
}
