use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Family, TrustError, call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Failure {
    #[serde(rename = "failure")]
    pub code: String,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub version: Option<u64>,
    #[serde(default)]
    pub statement: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict<T> {
    Accepted(T),
    Refused(Failure),
}

impl<T> Verdict<T> {
    pub fn accepted(self) -> Option<T> {
        match self {
            Self::Accepted(value) => Some(value),
            Self::Refused(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyTransition {
    pub previous_key_fingerprint: String,
    pub retired_at: String,
    pub signature: String,
}

pub const SCOPE_EXTERNAL: &str = "external";
pub const SCOPE_INTERNAL_PQ: &str = "internal-pq";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatementKey {
    pub scope: String,
    pub key_algorithm: String,
    pub key_fingerprint: String,
    #[serde(default)]
    pub key_transitions: Vec<KeyTransition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub account_id: String,
    pub address: String,
    pub issued_at: String,
    #[serde(default)]
    pub key_algorithm: String,
    #[serde(default)]
    pub key_fingerprint: String,
    #[serde(default)]
    pub key_transitions: Vec<KeyTransition>,
    #[serde(default)]
    pub keys: Vec<StatementKey>,
    pub signing_key_fingerprint: String,
    pub version: u64,
}

impl Statement {
    pub fn key(&self, scope: &str) -> Option<StatementKey> {
        if self.keys.is_empty() {
            return (scope == SCOPE_EXTERNAL).then(|| StatementKey {
                scope: SCOPE_EXTERNAL.to_owned(),
                key_algorithm: self.key_algorithm.clone(),
                key_fingerprint: self.key_fingerprint.clone(),
                key_transitions: self.key_transitions.clone(),
            });
        }
        self.keys.iter().find(|k| k.scope == scope).cloned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailIdentity {
    pub account_id: String,
    pub label: String,
    pub delegation_revision: i64,
    pub authority_epoch: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transitions {
    key_transitions: Vec<KeyTransition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Directory {
    pub statement: Statement,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Signed {
    pub statement: Map<String, Value>,
    #[serde(default)]
    pub canonical: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delegation<'a> {
    pub statement: &'a str,
    pub statement_signature: &'a str,
    pub public_key_armored: &'a str,
    pub id: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct Transition<'a> {
    pub scope: &'a str,
    pub account_id: &'a str,
    pub new_key_fingerprint: &'a str,
    pub previous_key_fingerprint: &'a str,
    pub signature: &'a str,
    pub previous_public_key: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub fingerprint: String,
    pub version: u8,
    pub label: String,
    #[serde(default)]
    pub user_ids: Vec<String>,
    #[serde(default)]
    pub private: bool,
}

pub fn inspect(armored: &str) -> Result<KeyInfo, TrustError> {
    call(
        Family::Keys,
        &serde_json::json!({"op": "inspect", "armored": armored}),
    )
}

fn verdict<T: DeserializeOwned>(request: &Value) -> Result<Verdict<T>, TrustError> {
    let result: Value = call(Family::Trust, request)?;
    if result.get("failure").is_some() {
        return serde_json::from_value(result)
            .map(Verdict::Refused)
            .map_err(|_| TrustError::Response);
    }
    serde_json::from_value(result)
        .map(Verdict::Accepted)
        .map_err(|_| TrustError::Response)
}

#[derive(Debug, Clone, Copy)]
pub struct ServedKeys<'a> {
    pub external: &'a str,
    pub internal_pq: Option<&'a str>,
}

pub fn directory(
    statement_raw: &str,
    signature: &str,
    served: ServedKeys<'_>,
    address: &str,
    signing_key: &str,
) -> Result<Verdict<Directory>, TrustError> {
    verdict(&serde_json::json!({
        "op": "directory",
        "statementRaw": statement_raw,
        "signature": signature,
        "publicKey": served.external,
        "pqPublicKey": served.internal_pq.unwrap_or_default(),
        "address": address,
        "signingKey": signing_key,
    }))
}

pub fn transitions(
    statement_raw: &str,
    scope: &str,
    pages: &[String],
) -> Result<Verdict<Vec<KeyTransition>>, TrustError> {
    let out: Verdict<Transitions> = verdict(&serde_json::json!({
        "op": "transitions",
        "statementRaw": statement_raw,
        "scope": scope,
        "transitionPages": pages,
    }))?;
    Ok(match out {
        Verdict::Accepted(t) => Verdict::Accepted(t.key_transitions),
        Verdict::Refused(f) => Verdict::Refused(f),
    })
}

pub fn mail_identity(
    identity: &Value,
    public_key: &str,
    signing_key: &str,
) -> Result<Verdict<MailIdentity>, TrustError> {
    verdict(&serde_json::json!({
        "op": "mailIdentity",
        "mailIdentity": identity,
        "publicKey": public_key,
        "signingKey": signing_key,
    }))
}

pub fn key_transition(t: Transition<'_>) -> Result<Verdict<()>, TrustError> {
    let out: Verdict<Map<String, Value>> = verdict(&serde_json::json!({
        "op": "keyTransition",
        "scope": t.scope,
        "accountId": t.account_id,
        "newKeyFingerprint": t.new_key_fingerprint,
        "previousKeyFingerprint": t.previous_key_fingerprint,
        "signature": t.signature,
        "previousPublicKey": t.previous_public_key,
    }))?;
    Ok(match out {
        Verdict::Accepted(_) => Verdict::Accepted(()),
        Verdict::Refused(f) => Verdict::Refused(f),
    })
}

pub fn delegation(
    d: Delegation<'_>,
    address: &str,
    received_at_unix: i64,
    min_version: u64,
    signing_key: &str,
) -> Result<Verdict<Signed>, TrustError> {
    verdict(&serde_json::json!({
        "op": "delegation",
        "delegation": d,
        "address": address,
        "receivedAt": received_at_unix,
        "minVersion": min_version,
        "signingKey": signing_key,
    }))
}

pub fn read_delegation(
    d: Delegation<'_>,
    address: &str,
    now_unix: i64,
    min_version: u64,
    signing_key: &str,
) -> Result<Verdict<Signed>, TrustError> {
    verdict(&serde_json::json!({
        "op": "readDelegation",
        "delegation": d,
        "address": address,
        "nowUnix": now_unix,
        "minVersion": min_version,
        "signingKey": signing_key,
    }))
}

pub fn sender_mismatch(pairs: &[(&str, &str)]) -> Result<Vec<bool>, TrustError> {
    #[derive(Deserialize)]
    struct Out {
        mismatch: Vec<bool>,
    }
    let pairs: Vec<Value> = pairs
        .iter()
        .map(|(attested, claimed)| serde_json::json!({"attested": attested, "claimed": claimed}))
        .collect();
    let out: Out = call(
        Family::Trust,
        &serde_json::json!({"op": "senderMismatch", "pairs": pairs}),
    )?;
    if out.mismatch.len() != pairs.len() {
        return Err(TrustError::Response);
    }
    Ok(out.mismatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_malformed_statement_is_a_refusal_not_an_error() {
        let served = ServedKeys {
            external: "",
            internal_pq: None,
        };
        let out = directory("", "", served, "a@thelemail.test", "").expect("bridge answers");
        match out {
            Verdict::Refused(f) => assert_eq!(f.code, "statementMalformed"),
            Verdict::Accepted(_) => panic!("empty statement accepted"),
        }
    }

    #[test]
    fn a_transition_without_a_signature_is_malformed() {
        let out = key_transition(Transition {
            scope: SCOPE_EXTERNAL,
            account_id: "a",
            new_key_fingerprint: "b",
            previous_key_fingerprint: "c",
            signature: "!",
            previous_public_key: "",
        })
        .expect("bridge answers");
        assert!(matches!(out, Verdict::Refused(f) if f.code == "malformed"));
    }

    #[test]
    fn an_unreadable_key_does_not_inspect() {
        assert!(inspect("not a key").is_err());
    }

    #[test]
    fn sender_pairs_come_back_in_order() {
        let out = sender_mismatch(&[
            ("nora@thelemail.test", "NORA@thelemail.test"),
            ("nora@thelemail.test", "zoe@thelemail.test"),
            ("", "zoe@thelemail.test"),
        ])
        .expect("bridge answers");
        assert_eq!(out, vec![false, true, false]);
    }
}
