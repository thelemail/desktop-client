use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviousKey {
    pub fingerprint: String,
    pub public_key_armored: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsistencyProof {
    pub from_size: u64,
    pub to_size: u64,
    pub hashes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningDelegation {
    pub id: String,
    #[serde(default)]
    pub address_id: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub signer_fingerprint: String,
    #[serde(default)]
    pub key_algorithm: String,
    pub public_key_armored: String,
    #[serde(default)]
    pub not_before: String,
    #[serde(default)]
    pub not_after: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
    #[serde(default)]
    pub statement: Option<String>,
    #[serde(default)]
    pub statement_signature: Option<String>,
    #[serde(default)]
    pub tlog_proof: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadDelegate {
    pub id: String,
    pub public_key_armored: String,
    pub statement: String,
    pub statement_signature: String,
    #[serde(default)]
    pub tlog_proof: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountLookup {
    pub account_id: String,
    pub email: String,
    #[serde(default)]
    pub full_name: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub shared: Option<bool>,
    pub public_key_armored: String,
    #[serde(default)]
    pub directory_statement_raw: Option<String>,
    #[serde(default)]
    pub directory_signature: String,
    #[serde(default)]
    pub previous_key: Option<PreviousKey>,
    #[serde(default)]
    pub tlog_proof: Option<String>,
    #[serde(default)]
    pub tlog_consistency: Option<ConsistencyProof>,
    #[serde(default)]
    pub delegations: Vec<SigningDelegation>,
    #[serde(default)]
    pub read_delegates: Vec<ReadDelegate>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LookupBody<'a> {
    email: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    tlog_since: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_key_fingerprint: Option<String>,
}

pub async fn lookup(
    api: Api<'_>,
    account_id: &str,
    email: &str,
    tlog_since: Option<u64>,
    previous_key_fingerprint: Option<&str>,
) -> Result<AccountLookup, ApiError> {
    let body = LookupBody {
        email,
        tlog_since: tlog_since.filter(|s| *s > 0),
        previous_key_fingerprint: previous_key_fingerprint
            .filter(|f| !f.is_empty())
            .map(str::to_lowercase),
    };
    api.json(account_id, Call::post("/v1/accounts/lookup").json(&body))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_lookup_reads_with_defaults() {
        let l: AccountLookup = serde_json::from_value(serde_json::json!({
            "accountId": "a", "email": "nora@thelemail.test", "publicKeyArmored": "k",
            "directoryStatement": {"version": 1}, "directorySignature": "s"
        }))
        .unwrap();
        assert_eq!(l.directory_statement_raw, None);
        assert!(l.delegations.is_empty() && l.read_delegates.is_empty());
        assert_eq!(l.previous_key, None);
    }
}
