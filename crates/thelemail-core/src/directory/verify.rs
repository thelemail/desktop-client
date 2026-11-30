use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use thelemail_store::directory::{Pins, SeenRecord, seen, upsert_seen};
use thelemail_trust::verify::{self as trust, Transition, Verdict};

use super::codes::{
    Details, DirectoryCode, PENDING_TLOG_CODES, Refusal, TlogCheck, TlogOutcome, TransitionState,
};
use super::roots::Root;
use super::{Stop, Unreachable};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyTransition {
    pub previous_key_fingerprint: String,
    pub retired_at: String,
    pub retired_at_millis: i64,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Statement {
    pub account_id: String,
    pub address: String,
    pub issued_at: String,
    pub key_algorithm: String,
    pub key_fingerprint: String,
    #[serde(default)]
    pub key_transitions: Vec<KeyTransition>,
    pub signing_key_fingerprint: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousKey {
    pub fingerprint: String,
    pub public_key_armored: String,
}

#[derive(Debug, Clone, Copy)]
pub struct Served<'a> {
    pub public_key_armored: &'a str,
    pub statement_raw: Option<&'a str>,
    pub signature: &'a str,
    pub previous_key: Option<&'a PreviousKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionResult {
    pub previous_fingerprint: String,
    pub retired_at: String,
    pub retired_at_millis: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verification {
    pub statement: Statement,
    pub public_key_armored: String,
    pub verified_at_millis: i64,
    pub first_contact: bool,
    pub tlog: TlogOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<TransitionResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OwnStatement {
    Verified {
        statement: Statement,
    },
    Pending {
        statement: Statement,
        code: DirectoryCode,
    },
    Unverified {
        statement: Statement,
        code: DirectoryCode,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct OwnKey<'a> {
    pub account_id: &'a str,
    pub key_fingerprint: &'a str,
}

pub(crate) fn strict_base64(value: &str) -> Option<Vec<u8>> {
    if value.is_empty() || !value.len().is_multiple_of(4) {
        return None;
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
    {
        return None;
    }
    STANDARD.decode(value).ok()
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn timestamp_millis(value: &str) -> Option<i64> {
    let b = value.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' {
        return None;
    }
    if b[16] != b':' || b[19] != b'Z' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = value.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    let days = days_from_civil(num(0..4)?, num(5..7)?, num(8..10)?);
    let secs = days * 86_400 + num(11..13)? * 3_600 + num(14..16)? * 60 + num(17..19)?;
    secs.checked_mul(1_000)
}

fn statement_of(raw: trust::Statement) -> Result<Statement, Stop> {
    let key_transitions = raw
        .key_transitions
        .into_iter()
        .map(|t| {
            Some(KeyTransition {
                retired_at_millis: timestamp_millis(&t.retired_at)?,
                previous_key_fingerprint: t.previous_key_fingerprint,
                retired_at: t.retired_at,
                signature: t.signature,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Stop::Unreachable(Unreachable::Verifier))?;
    Ok(Statement {
        account_id: raw.account_id,
        address: raw.address,
        issued_at: raw.issued_at,
        key_algorithm: raw.key_algorithm,
        key_fingerprint: raw.key_fingerprint,
        key_transitions,
        signing_key_fingerprint: raw.signing_key_fingerprint,
        version: raw.version,
    })
}

fn field(
    statement: &Option<serde_json::Map<String, serde_json::Value>>,
    name: &str,
) -> Option<String> {
    statement.as_ref()?.get(name)?.as_str().map(str::to_owned)
}

fn refusal_details(
    failure: &trust::Failure,
    code: DirectoryCode,
    served: &Served<'_>,
    requested: &str,
    root: &Root,
) -> Details {
    let mut d = Details {
        requested_address: Some(requested.to_owned()),
        ..Details::default()
    };
    let st = &failure.statement;
    match code {
        DirectoryCode::StatementMalformed => {
            d.statement_error = failure.detail.clone();
            d.statement_field = failure.field.clone();
        }
        DirectoryCode::SigningKeyMismatch => {
            d.expected_signer_fingerprint = Some(root.fingerprint.clone());
            d.actual_signer_fingerprint = field(st, "signingKeyFingerprint");
        }
        DirectoryCode::SignatureInvalid => {
            d.expected_signer_fingerprint = Some(root.fingerprint.clone());
        }
        DirectoryCode::AddressMismatch => {
            d.statement_address = field(st, "address").map(|a| a.to_lowercase());
        }
        DirectoryCode::FingerprintMismatch => {
            d.signed_key_fingerprint = field(st, "keyFingerprint");
            d.served_key_fingerprint = trust::inspect(served.public_key_armored)
                .ok()
                .map(|k| k.fingerprint.to_lowercase());
        }
        DirectoryCode::AlgorithmMismatch => {
            d.key_algorithm = field(st, "keyAlgorithm");
            d.served_key_algorithm = trust::inspect(served.public_key_armored)
                .ok()
                .map(|k| k.label);
        }
        _ => {}
    }
    d
}

pub fn check_statement(
    served: &Served<'_>,
    requested: &str,
    root: &Root,
) -> Result<Statement, Stop> {
    let raw = served
        .statement_raw
        .filter(|raw| strict_base64(raw).is_some());
    let Some(raw) = raw else {
        return Err(Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::StatementMalformed,
            Details {
                requested_address: Some(requested.to_owned()),
                statement_error: Some("missing".to_owned()),
                ..Details::default()
            },
        ))));
    };
    let verdict = trust::directory(
        raw,
        served.signature,
        served.public_key_armored,
        requested,
        &root.armored,
    )
    .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?;
    match verdict {
        Verdict::Accepted(directory) => statement_of(directory.statement),
        Verdict::Refused(failure) => {
            let code = DirectoryCode::from_trust(&failure.code)
                .ok_or(Stop::Unreachable(Unreachable::Verifier))?;
            let details = refusal_details(&failure, code, served, requested, root);
            Err(Stop::Refused(Box::new(Refusal::new(code, details))))
        }
    }
}

pub fn transition_from<'a>(
    stmt: &'a Statement,
    previous_fingerprint: &str,
) -> Option<&'a KeyTransition> {
    let want = previous_fingerprint.to_lowercase();
    stmt.key_transitions
        .iter()
        .find(|t| t.previous_key_fingerprint == want)
}

fn previous_key_matching(previous: Option<&PreviousKey>, fingerprint: &str) -> Option<String> {
    let previous = previous.filter(|p| !p.public_key_armored.is_empty())?;
    let key = trust::inspect(&previous.public_key_armored).ok()?;
    (key.fingerprint.to_lowercase() == fingerprint).then(|| previous.public_key_armored.clone())
}

fn endorsement(
    stmt: &Statement,
    previous_fingerprint: &str,
    signature: &str,
    previous_armored: &str,
) -> Result<Verdict<()>, Stop> {
    trust::key_transition(Transition {
        account_id: &stmt.account_id,
        new_key_fingerprint: &stmt.key_fingerprint,
        previous_key_fingerprint: previous_fingerprint,
        signature,
        previous_public_key: previous_armored,
    })
    .map_err(|_| Stop::Unreachable(Unreachable::Verifier))
}

pub fn verified_previous_key(
    stmt: &Statement,
    previous: Option<&PreviousKey>,
    fingerprint: &str,
) -> Option<(String, KeyTransition)> {
    let transition = transition_from(stmt, fingerprint)?;
    let armored = previous_key_matching(previous, &transition.previous_key_fingerprint)?;
    match endorsement(
        stmt,
        &transition.previous_key_fingerprint,
        &transition.signature,
        &armored,
    ) {
        Ok(Verdict::Accepted(())) => Some((armored, transition.clone())),
        _ => None,
    }
}

fn rolled_back(seen: Option<&SeenRecord>, stmt: &Statement) -> bool {
    seen.is_some_and(|s| {
        stmt.version < s.version
            || (stmt.version == s.version
                && s.key_fingerprint.to_lowercase() != stmt.key_fingerprint)
    })
}

fn store(err: thelemail_store::StoreError) -> Stop {
    tracing::warn!(error = %err, "directory pins");
    Stop::Unreachable(Unreachable::Store)
}

fn with_tlog(stop: Stop, tlog: &TlogOutcome) -> Stop {
    match stop {
        Stop::Refused(mut r) => {
            if r.tlog.is_none() {
                r.tlog = Some(tlog.clone());
            }
            Stop::Refused(r)
        }
        other => other,
    }
}

pub fn settle(
    conn: &Connection,
    served: &Served<'_>,
    stmt: Statement,
    requested: &str,
    tlog: &TlogCheck,
    accept: Option<&str>,
    now_ms: i64,
) -> Result<Verification, Stop> {
    let tx = conn.unchecked_transaction().map_err(|e| store(e.into()))?;
    let out = settle_in(&tx, served, stmt, requested, tlog, accept, now_ms)
        .map_err(|stop| with_tlog(stop, &tlog.outcome))?;
    tx.commit().map_err(|e| store(e.into()))?;
    Ok(out)
}

fn settle_in(
    conn: &Connection,
    served: &Served<'_>,
    stmt: Statement,
    requested: &str,
    tlog: &TlogCheck,
    accept: Option<&str>,
    now_ms: i64,
) -> Result<Verification, Stop> {
    let address = stmt.address.to_lowercase();
    let previous = seen(conn, Pins::Contacts, &address).map_err(store)?;
    if let Some(s) = previous.as_ref().filter(|s| rolled_back(Some(s), &stmt)) {
        return Err(Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::VersionRolledBack,
            Details {
                requested_address: Some(requested.to_owned()),
                previous_version: Some(s.version),
                current_version: Some(stmt.version),
                previous_fingerprint: Some(s.key_fingerprint.to_lowercase()),
                current_fingerprint: Some(stmt.key_fingerprint.clone()),
                ..Details::default()
            },
        ))));
    }

    let mut transition = None;
    if let Some(s) = previous.as_ref() {
        let pinned = s.key_fingerprint.to_lowercase();
        if pinned != stmt.key_fingerprint {
            let change = Details {
                requested_address: Some(requested.to_owned()),
                previous_fingerprint: Some(pinned.clone()),
                current_fingerprint: Some(stmt.key_fingerprint.clone()),
                previous_version: Some(s.version),
                current_version: Some(stmt.version),
                previous_verified_at_millis: Some(s.last_seen_at),
                ..Details::default()
            };
            let accepted = accept.is_some_and(|a| a.to_lowercase() == stmt.key_fingerprint);
            if !accepted {
                transition = Some(resolve_change(served, &stmt, s, &pinned, change, tlog)?);
            }
        }
    }

    if let Some(enforced) = &tlog.enforced {
        return Err(Stop::Refused(Box::new(enforced.clone())));
    }

    upsert_seen(
        conn,
        Pins::Contacts,
        &SeenRecord {
            address,
            version: stmt.version.max(previous.as_ref().map_or(0, |s| s.version)),
            key_fingerprint: stmt.key_fingerprint.clone(),
            account_id: Some(stmt.account_id.clone()),
            first_seen_at: previous.as_ref().map_or(now_ms, |s| s.first_seen_at),
            last_seen_at: now_ms,
        },
    )
    .map_err(store)?;

    Ok(Verification {
        statement: stmt,
        public_key_armored: served.public_key_armored.to_owned(),
        verified_at_millis: now_ms,
        first_contact: previous.is_none(),
        tlog: tlog.outcome.clone(),
        transition,
    })
}

fn resolve_change(
    served: &Served<'_>,
    stmt: &Statement,
    seen: &SeenRecord,
    pinned: &str,
    change: Details,
    tlog: &TlogCheck,
) -> Result<TransitionResult, Stop> {
    let prompt = |state: TransitionState, tlog_code: Option<DirectoryCode>| {
        if let Some(enforced) = &tlog.enforced {
            return Stop::Refused(Box::new(enforced.clone()));
        }
        Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::FingerprintChanged,
            Details {
                transition: Some(state),
                tlog_code,
                ..change.clone()
            },
        )))
    };
    let Some(element) = transition_from(stmt, pinned) else {
        return Err(prompt(TransitionState::Absent, None));
    };
    if seen
        .account_id
        .as_deref()
        .is_some_and(|a| !a.is_empty() && a != stmt.account_id)
    {
        return Err(prompt(TransitionState::AccountChanged, None));
    }
    let Some(previous_armored) = previous_key_matching(served.previous_key, pinned) else {
        return Err(prompt(TransitionState::PreviousKeyUnavailable, None));
    };
    if let Verdict::Refused(failure) =
        endorsement(stmt, pinned, &element.signature, &previous_armored)?
    {
        return Err(Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::KeyTransitionInvalid,
            Details {
                transition_error: Some(failure.code),
                ..change
            },
        ))));
    }
    if !tlog.verified() {
        let tlog_code = tlog.failed_code();
        match tlog_code {
            Some(code) if PENDING_TLOG_CODES.contains(&code) => {
                return Err(Stop::Refused(Box::new(Refusal::new(
                    DirectoryCode::TlogPending,
                    Details {
                        retired_at_millis: Some(element.retired_at_millis),
                        tlog_code,
                        ..change
                    },
                ))));
            }
            _ => return Err(prompt(TransitionState::LogUnverified, tlog_code)),
        }
    }
    Ok(TransitionResult {
        previous_fingerprint: pinned.to_owned(),
        retired_at: element.retired_at.clone(),
        retired_at_millis: element.retired_at_millis,
    })
}

pub fn settle_own(
    conn: &Connection,
    stmt: Statement,
    expected: OwnKey<'_>,
    tlog: &TlogCheck,
    now_ms: i64,
) -> Result<OwnStatement, Stop> {
    if stmt.account_id != expected.account_id
        || stmt.key_fingerprint != expected.key_fingerprint.to_lowercase()
    {
        return Ok(OwnStatement::Unverified {
            statement: stmt,
            code: DirectoryCode::FingerprintChanged,
        });
    }
    let address = stmt.address.to_lowercase();
    let tx = conn.unchecked_transaction().map_err(|e| store(e.into()))?;
    let pinned = seen(&tx, Pins::Contacts, &address).map_err(store)?;
    let baseline = seen(&tx, Pins::Own, &address).map_err(store)?;
    if rolled_back(pinned.as_ref(), &stmt) || rolled_back(baseline.as_ref(), &stmt) {
        return Ok(OwnStatement::Unverified {
            statement: stmt,
            code: DirectoryCode::VersionRolledBack,
        });
    }
    if let Some(code) = tlog
        .failed_code()
        .filter(|c| PENDING_TLOG_CODES.contains(c))
    {
        return Ok(OwnStatement::Pending {
            statement: stmt,
            code,
        });
    }
    if let Some(enforced) = &tlog.enforced {
        return Err(Stop::Refused(Box::new(enforced.clone())));
    }
    upsert_seen(
        &tx,
        Pins::Own,
        &SeenRecord {
            address,
            version: stmt.version.max(baseline.as_ref().map_or(0, |b| b.version)),
            key_fingerprint: stmt.key_fingerprint.clone(),
            account_id: Some(stmt.account_id.clone()),
            first_seen_at: baseline.as_ref().map_or(now_ms, |b| b.first_seen_at),
            last_seen_at: now_ms,
        },
    )
    .map_err(store)?;
    tx.commit().map_err(|e| store(e.into()))?;
    Ok(OwnStatement::Verified { statement: stmt })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statement_timestamps_become_epoch_milliseconds() {
        assert_eq!(timestamp_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            timestamp_millis("2026-10-01T12:00:00Z"),
            Some(1_790_856_000_000)
        );
        assert_eq!(
            timestamp_millis("2024-02-29T23:59:59Z"),
            Some(1_709_251_199_000)
        );
        assert_eq!(timestamp_millis("2026-10-01T12:00:00.5Z"), None);
        assert_eq!(timestamp_millis("2026-10-01 12:00:00Z"), None);
    }

    #[test]
    fn only_canonical_standard_base64_counts_as_statement_bytes() {
        assert_eq!(strict_base64("AAAA"), Some(vec![0, 0, 0]));
        assert_eq!(strict_base64("AA=="), Some(vec![0]));
        assert_eq!(strict_base64("AB=="), None);
        assert_eq!(strict_base64("AA"), None);
        assert_eq!(strict_base64("AA\n=="), None);
        assert_eq!(strict_base64("-_=="), None);
        assert_eq!(strict_base64(""), None);
    }
}
