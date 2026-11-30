use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use serde::{Deserialize, Serialize};
use thelemail_trust::verify::{self as trust, Delegation, Verdict};

use super::Unreachable;
use super::codes::DelegationCode;
use super::roots::{Root, js_trim};

pub const READ_DELEGATION_PERMISSION: &str = "decrypt-forwarded";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegationStatement {
    pub account_id: String,
    pub address: String,
    pub delegation_id: String,
    pub issued_at: String,
    pub key_algorithm: String,
    pub not_after: String,
    pub not_before: String,
    pub revoked_at: Option<String>,
    pub signer_fingerprint: String,
    pub signing_key_fingerprint: String,
    pub version: serde_json::Number,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadDelegationStatement {
    pub account_id: String,
    pub address: String,
    pub encryption_key_fingerprint: String,
    pub issued_at: String,
    pub key_algorithm: String,
    pub not_before: String,
    pub permissions: Vec<String>,
    pub read_delegation_id: String,
    pub revoked_at: Option<String>,
    pub signing_key_fingerprint: String,
    pub version: serde_json::Number,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedReadDelegate {
    pub statement: ReadDelegationStatement,
    pub canonical: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct Signed<'a> {
    pub id: &'a str,
    pub public_key_armored: &'a str,
    pub statement: Option<&'a str>,
    pub statement_signature: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DelegationStop {
    Refused(DelegationCode),
    Unreachable(Unreachable),
}

fn atob(value: &str) -> Option<Vec<u8>> {
    let cleaned: String = value
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r'))
        .collect();
    let trimmed = if cleaned.len().is_multiple_of(4) {
        cleaned
            .strip_suffix("==")
            .or_else(|| cleaned.strip_suffix('='))
            .unwrap_or(&cleaned)
    } else {
        &cleaned
    };
    if trimmed.len() % 4 == 1 || trimmed.contains('=') {
        return None;
    }
    base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::RequireNone),
    )
    .decode(trimmed)
    .ok()
    .or_else(|| STANDARD_NO_PAD.decode(trimmed).ok())
}

fn parse<T: for<'de> Deserialize<'de>>(raw: &[u8]) -> Option<T> {
    let value: serde_json::Value = serde_json::from_slice(raw).ok()?;
    let revoked = value.as_object()?.get("revokedAt")?;
    if !(revoked.is_null() || revoked.is_string()) {
        return None;
    }
    serde_json::from_value(value).ok()
}

fn failure(code: &str) -> DelegationStop {
    DelegationCode::from_trust(code)
        .map(DelegationStop::Refused)
        .unwrap_or(DelegationStop::Unreachable(Unreachable::Verifier))
}

pub fn verify_delegation(
    d: Signed<'_>,
    requested: &str,
    root: &Root,
) -> Result<DelegationStatement, DelegationStop> {
    let (Some(statement), Some(signature)) = (
        d.statement.filter(|s| !s.is_empty()),
        d.statement_signature.filter(|s| !s.is_empty()),
    ) else {
        return Err(DelegationStop::Refused(DelegationCode::StatementMalformed));
    };
    let raw = atob(statement).ok_or(DelegationStop::Unreachable(Unreachable::Verifier))?;
    let parsed: DelegationStatement =
        parse(&raw).ok_or(DelegationStop::Refused(DelegationCode::StatementMalformed))?;
    if parsed.signing_key_fingerprint.to_lowercase() != root.fingerprint {
        return Err(DelegationStop::Refused(DelegationCode::SigningKeyMismatch));
    }
    if parsed.address.to_lowercase() != requested.to_lowercase() {
        return Err(DelegationStop::Refused(DelegationCode::AddressMismatch));
    }
    if parsed.delegation_id != d.id {
        return Err(DelegationStop::Refused(DelegationCode::DelegationMismatch));
    }
    let verdict = trust::delegation(
        Delegation {
            statement,
            statement_signature: signature,
            public_key_armored: d.public_key_armored,
            id: d.id,
        },
        requested,
        0,
        0,
        &root.armored,
    )
    .map_err(|_| DelegationStop::Unreachable(Unreachable::Verifier))?;
    match verdict {
        Verdict::Accepted(_) => Ok(parsed),
        Verdict::Refused(f) => match f.code.as_str() {
            "notYetValid" | "expired" | "revoked" | "stale" if f.statement.is_some() => Ok(parsed),
            code => Err(failure(code)),
        },
    }
}

pub fn verify_read_delegate(
    d: Signed<'_>,
    requested: &str,
    now_millis: i64,
    root: &Root,
) -> Result<AcceptedReadDelegate, DelegationStop> {
    let address = js_trim(requested).to_lowercase();
    let statement = d.statement.unwrap_or_default();
    let signature = d.statement_signature.unwrap_or_default();
    let raw = atob(statement).ok_or(DelegationStop::Unreachable(Unreachable::Verifier))?;
    let parsed: ReadDelegationStatement =
        parse(&raw).ok_or(DelegationStop::Refused(DelegationCode::StatementMalformed))?;
    if parsed.signing_key_fingerprint.to_lowercase() != root.fingerprint {
        return Err(DelegationStop::Refused(DelegationCode::SigningKeyMismatch));
    }
    if parsed.address.to_lowercase() != address {
        return Err(DelegationStop::Refused(DelegationCode::AddressMismatch));
    }
    if parsed.read_delegation_id != d.id {
        return Err(DelegationStop::Refused(DelegationCode::DelegationMismatch));
    }
    if parsed.revoked_at.is_some() {
        return Err(DelegationStop::Refused(DelegationCode::Revoked));
    }
    if parsed.permissions.len() != 1 || parsed.permissions[0] != READ_DELEGATION_PERMISSION {
        return Err(DelegationStop::Refused(DelegationCode::PermissionMismatch));
    }
    let key = trust::inspect(d.public_key_armored)
        .map_err(|_| DelegationStop::Unreachable(Unreachable::Verifier))?;
    if key.private {
        return Err(DelegationStop::Refused(DelegationCode::NotEncryptionOnly));
    }
    let verdict = trust::read_delegation(
        Delegation {
            statement,
            statement_signature: signature,
            public_key_armored: d.public_key_armored,
            id: d.id,
        },
        &address,
        now_millis.div_euclid(1_000).max(1),
        0,
        &root.armored,
    )
    .map_err(|_| DelegationStop::Unreachable(Unreachable::Verifier))?;
    match verdict {
        Verdict::Accepted(signed) => {
            let canonical = signed
                .canonical
                .as_deref()
                .and_then(|c| base64::engine::general_purpose::STANDARD.decode(c).ok())
                .ok_or(DelegationStop::Unreachable(Unreachable::Verifier))?;
            Ok(AcceptedReadDelegate {
                statement: parsed,
                canonical,
            })
        }
        Verdict::Refused(f) => Err(failure(&f.code)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_base64_reads_what_atob_reads() {
        assert_eq!(atob("AA=="), Some(vec![0]));
        assert_eq!(atob("AA"), Some(vec![0]));
        assert_eq!(atob("A A=\n="), Some(vec![0]));
        assert_eq!(atob("AB=="), Some(vec![0]));
        assert_eq!(atob("A"), None);
        assert_eq!(atob("A=A="), None);
        assert_eq!(atob("-_=="), None);
    }
}
