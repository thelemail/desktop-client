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
    pub revocation_serve_until: Option<String>,
    #[serde(default)]
    pub created_at: String,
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
pub struct LookupPqKey {
    pub public_key_armored: String,
    #[serde(default)]
    pub previous_key: Option<PreviousKey>,
    #[serde(default)]
    pub key_transition_pages: Vec<String>,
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
    pub key_transition_pages: Vec<String>,
    #[serde(default)]
    pub pq_key: Option<LookupPqKey>,
    #[serde(default)]
    pub mail_identity: Option<serde_json::Value>,
    #[serde(default)]
    pub tlog_proof: Option<String>,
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
    previous_key_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_pq_key_fingerprint: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Previous<'a> {
    pub key: Option<&'a str>,
    pub pq_key: Option<&'a str>,
}

fn fingerprint(value: Option<&str>) -> Option<String> {
    value.filter(|f| !f.is_empty()).map(str::to_lowercase)
}

pub async fn lookup(
    api: Api<'_>,
    account_id: &str,
    email: &str,
    previous: Previous<'_>,
) -> Result<AccountLookup, ApiError> {
    let body = LookupBody {
        email,
        previous_key_fingerprint: fingerprint(previous.key),
        previous_pq_key_fingerprint: fingerprint(previous.pq_key),
    };
    api.json(account_id, Call::post("/v1/accounts/lookup").json(&body))
        .await
}

#[derive(Deserialize)]
struct LogRecords {
    records: Vec<serde_json::Value>,
}

pub async fn log_records(
    api: Api<'_>,
    account_id: &str,
    label: &str,
) -> Result<Vec<serde_json::Value>, ApiError> {
    let product = label
        .strip_prefix("product:")
        .and_then(|rest| rest.split_once(':'));
    let body = match product {
        Some((product, owner)) => serde_json::json!({"accountId": owner, "product": product}),
        None => serde_json::json!({"email": label}),
    };
    api.json::<LogRecords>(
        account_id,
        Call::post("/v1/accounts/lookup/records").json(&body),
    )
    .await
    .map(|page| page.records)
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
        assert_eq!(l.pq_key, None);
        assert!(l.key_transition_pages.is_empty() && l.mail_identity.is_none());
    }

    #[test]
    fn a_dual_key_lookup_reads_the_post_quantum_key() {
        let l: AccountLookup = serde_json::from_value(serde_json::json!({
            "accountId": "a", "email": "nora@thelemail.test", "publicKeyArmored": "k",
            "pqKey": {
                "publicKeyArmored": "pq",
                "previousKey": {"fingerprint": "ab", "publicKeyArmored": "old"},
                "keyTransitionPages": ["{}"]
            },
            "keyTransitionPages": ["{\"keyTransitions\":[]}"],
            "mailIdentity": {"authorityEpoch": 1}
        }))
        .unwrap();
        let pq = l.pq_key.expect("pq key");
        assert_eq!(pq.public_key_armored, "pq");
        assert_eq!(pq.previous_key.expect("previous").fingerprint, "ab");
        assert_eq!(pq.key_transition_pages.len(), 1);
        assert_eq!(l.key_transition_pages.len(), 1);
        assert!(l.mail_identity.is_some());
    }
}
