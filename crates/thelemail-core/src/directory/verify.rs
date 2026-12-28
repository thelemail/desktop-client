use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use thelemail_store::directory::{
    IdentityMark, Pins, SeenRecord, own_post_quantum, seen, upsert_seen,
};
use thelemail_trust::verify::{
    self as trust, SCOPE_EXTERNAL, SCOPE_INTERNAL_PQ, ServedKeys, Transition, Verdict,
};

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
pub struct ScopedKey {
    pub key_algorithm: String,
    pub key_fingerprint: String,
    #[serde(default)]
    pub key_transitions: Vec<KeyTransition>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pq_key: Option<ScopedKey>,
    pub signing_key_fingerprint: String,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviousKey {
    pub fingerprint: String,
    pub public_key_armored: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Served<'a> {
    pub public_key_armored: &'a str,
    pub statement_raw: Option<&'a str>,
    pub signature: &'a str,
    pub previous_key: Option<&'a PreviousKey>,
    pub transition_pages: &'a [String],
    pub pq_public_key_armored: Option<&'a str>,
    pub pq_previous_key: Option<&'a PreviousKey>,
    pub pq_transition_pages: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityCheck {
    Absent,
    Pending,
    Verified(IdentityMark),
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pq_public_key_armored: Option<String>,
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
    pub pq_key_fingerprint: Option<&'a str>,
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

fn transitions_of(raw: Vec<trust::KeyTransition>) -> Result<Vec<KeyTransition>, Stop> {
    raw.into_iter()
        .map(|t| {
            Some(KeyTransition {
                retired_at_millis: timestamp_millis(&t.retired_at)?,
                previous_key_fingerprint: t.previous_key_fingerprint,
                retired_at: t.retired_at,
                signature: t.signature,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(Stop::Unreachable(Unreachable::Verifier))
}

fn paged(
    raw: &str,
    scope: &str,
    pages: &[String],
    inline: Vec<trust::KeyTransition>,
    requested: &str,
) -> Result<Vec<KeyTransition>, Stop> {
    if pages.is_empty() {
        return transitions_of(inline);
    }
    match trust::transitions(raw, scope, pages)
        .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?
    {
        Verdict::Accepted(all) => transitions_of(all),
        Verdict::Refused(failure) => Err(Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::TransitionsBroken,
            Details {
                requested_address: Some(requested.to_owned()),
                statement_error: failure.detail,
                statement_field: Some(scope.to_owned()),
                ..Details::default()
            },
        )))),
    }
}

fn statement_of(
    raw: trust::Statement,
    statement_raw: &str,
    served: &Served<'_>,
    requested: &str,
) -> Result<Statement, Stop> {
    let external = raw
        .key(SCOPE_EXTERNAL)
        .ok_or(Stop::Unreachable(Unreachable::Verifier))?;
    let pq_key = match raw.key(SCOPE_INTERNAL_PQ) {
        Some(k) => Some(ScopedKey {
            key_transitions: paged(
                statement_raw,
                SCOPE_INTERNAL_PQ,
                served.pq_transition_pages,
                k.key_transitions,
                requested,
            )?,
            key_algorithm: k.key_algorithm,
            key_fingerprint: k.key_fingerprint,
        }),
        None => None,
    };
    Ok(Statement {
        key_transitions: paged(
            statement_raw,
            SCOPE_EXTERNAL,
            served.transition_pages,
            external.key_transitions,
            requested,
        )?,
        account_id: raw.account_id,
        address: raw.address,
        issued_at: raw.issued_at,
        key_algorithm: external.key_algorithm,
        key_fingerprint: external.key_fingerprint,
        pq_key,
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
    let keys = ServedKeys {
        external: served.public_key_armored,
        internal_pq: served.pq_public_key_armored,
    };
    let verdict = trust::directory(raw, served.signature, keys, requested, &root.armored)
        .map_err(|_| Stop::Unreachable(Unreachable::Verifier))?;
    match verdict {
        Verdict::Accepted(directory) => statement_of(directory.statement, raw, served, requested),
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
    transition_in(&stmt.key_transitions, previous_fingerprint)
}

fn transition_in<'a>(
    transitions: &'a [KeyTransition],
    previous_fingerprint: &str,
) -> Option<&'a KeyTransition> {
    let want = previous_fingerprint.to_lowercase();
    transitions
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
    scoped_endorsement(
        SCOPE_EXTERNAL,
        stmt,
        &stmt.key_fingerprint,
        previous_fingerprint,
        signature,
        previous_armored,
    )
}

fn scoped_endorsement(
    scope: &str,
    stmt: &Statement,
    new_fingerprint: &str,
    previous_fingerprint: &str,
    signature: &str,
    previous_armored: &str,
) -> Result<Verdict<()>, Stop> {
    trust::key_transition(Transition {
        scope,
        account_id: &stmt.account_id,
        new_key_fingerprint: new_fingerprint,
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

pub struct Checked<'a> {
    pub tlog: &'a TlogCheck,
    pub identity: IdentityCheck,
    pub accept: Option<&'a str>,
}

pub fn settle(
    conn: &Connection,
    served: &Served<'_>,
    stmt: Statement,
    requested: &str,
    checked: &Checked<'_>,
    now_ms: i64,
) -> Result<Verification, Stop> {
    let tx = conn.unchecked_transaction().map_err(|e| store(e.into()))?;
    let out = settle_in(&tx, served, stmt, requested, checked, now_ms)
        .map_err(|stop| with_tlog(stop, &checked.tlog.outcome))?;
    tx.commit().map_err(|e| store(e.into()))?;
    Ok(out)
}

fn settle_in(
    conn: &Connection,
    served: &Served<'_>,
    stmt: Statement,
    requested: &str,
    checked: &Checked<'_>,
    now_ms: i64,
) -> Result<Verification, Stop> {
    let (tlog, accept) = (checked.tlog, checked.accept);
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

    let accepted = accept.is_some_and(|a| a.to_lowercase() == stmt.key_fingerprint);
    let account_changed = previous.as_ref().is_some_and(|s| {
        s.account_id
            .as_deref()
            .is_some_and(|a| !a.is_empty() && a != stmt.account_id)
    });
    if let Some(s) = previous.as_ref().filter(|_| account_changed && !accepted) {
        if let Some(enforced) = &tlog.enforced {
            return Err(Stop::Refused(Box::new(enforced.clone())));
        }
        return Err(Stop::Refused(Box::new(Refusal::new(
            DirectoryCode::FingerprintChanged,
            Details {
                requested_address: Some(requested.to_owned()),
                previous_fingerprint: Some(s.key_fingerprint.to_lowercase()),
                current_fingerprint: Some(stmt.key_fingerprint.clone()),
                previous_version: Some(s.version),
                current_version: Some(stmt.version),
                previous_verified_at_millis: Some(s.last_seen_at),
                transition: Some(TransitionState::AccountChanged),
                post_quantum_lost: stmt.pq_key.is_none()
                    && s.pq_key_fingerprint
                        .as_deref()
                        .is_some_and(|p| !p.is_empty()),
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
            if !accepted {
                transition = Some(resolve_change(served, &stmt, s, &pinned, change, tlog)?);
            }
        }
    }

    let same_account = previous.as_ref().filter(|_| !account_changed);
    if let Some(s) = same_account {
        require_pq_continuity(served, &stmt, s, requested)?;
    }
    let pinned_identity = same_account.and_then(|s| s.identity);
    if let Some(pinned) = pinned_identity {
        let rolled_back = match checked.identity {
            IdentityCheck::Absent => true,
            IdentityCheck::Verified(mark) => mark < pinned,
            IdentityCheck::Pending => false,
        };
        if rolled_back {
            let current = match checked.identity {
                IdentityCheck::Verified(mark) => u64::try_from(mark.revision).ok(),
                _ => None,
            };
            return Err(Stop::Refused(Box::new(Refusal::new(
                DirectoryCode::MailIdentityRolledBack,
                Details {
                    requested_address: Some(requested.to_owned()),
                    previous_version: u64::try_from(pinned.revision).ok(),
                    current_version: current,
                    current_fingerprint: Some(stmt.key_fingerprint.clone()),
                    ..Details::default()
                },
            ))));
        }
    }

    if let Some(enforced) = &tlog.enforced {
        return Err(Stop::Refused(Box::new(enforced.clone())));
    }

    let identity = match checked.identity {
        IdentityCheck::Verified(mark) => Some(pinned_identity.map_or(mark, |p| p.max(mark))),
        _ => pinned_identity,
    };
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
            pq_key_fingerprint: stmt.pq_key.as_ref().map(|k| k.key_fingerprint.clone()),
            identity,
        },
    )
    .map_err(store)?;

    Ok(Verification {
        pq_public_key_armored: stmt
            .pq_key
            .as_ref()
            .and(served.pq_public_key_armored)
            .map(str::to_owned),
        statement: stmt,
        public_key_armored: served.public_key_armored.to_owned(),
        verified_at_millis: now_ms,
        first_contact: previous.is_none(),
        tlog: tlog.outcome.clone(),
        transition,
    })
}

fn require_pq_continuity(
    served: &Served<'_>,
    stmt: &Statement,
    seen: &SeenRecord,
    requested: &str,
) -> Result<(), Stop> {
    let Some(pinned) = seen
        .pq_key_fingerprint
        .as_deref()
        .filter(|f| !f.is_empty())
        .map(str::to_lowercase)
    else {
        return Ok(());
    };
    let refuse = |code: DirectoryCode, current: Option<String>, error: Option<String>| {
        Stop::Refused(Box::new(Refusal::new(
            code,
            Details {
                requested_address: Some(requested.to_owned()),
                previous_fingerprint: Some(pinned.clone()),
                current_fingerprint: current,
                transition_error: error,
                ..Details::default()
            },
        )))
    };
    let Some(current) = stmt.pq_key.as_ref() else {
        return Err(refuse(DirectoryCode::PqKeyRemoved, None, None));
    };
    if current.key_fingerprint == pinned {
        return Ok(());
    }
    let changed = || {
        refuse(
            DirectoryCode::PqKeyChanged,
            Some(current.key_fingerprint.clone()),
            None,
        )
    };
    let entry = transition_in(&current.key_transitions, &pinned).ok_or_else(changed)?;
    let previous = previous_key_matching(served.pq_previous_key, &pinned).ok_or_else(changed)?;
    match scoped_endorsement(
        SCOPE_INTERNAL_PQ,
        stmt,
        &current.key_fingerprint,
        &pinned,
        &entry.signature,
        &previous,
    )? {
        Verdict::Accepted(()) => Ok(()),
        Verdict::Refused(failure) => Err(refuse(
            DirectoryCode::KeyTransitionInvalid,
            Some(current.key_fingerprint.clone()),
            Some(failure.code),
        )),
    }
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
    let listed = stmt
        .pq_key
        .as_ref()
        .map(|k| k.key_fingerprint.to_lowercase());
    let local = expected.pq_key_fingerprint.map(str::to_lowercase);
    if listed != local {
        let code = if listed.is_none() {
            DirectoryCode::PqKeyRemoved
        } else {
            DirectoryCode::PqKeyChanged
        };
        return Ok(OwnStatement::Unverified {
            statement: stmt,
            code,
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
    if listed.is_none() && own_post_quantum(&tx).map_err(store)? {
        return Ok(OwnStatement::Unverified {
            statement: stmt,
            code: DirectoryCode::PqKeyRemoved,
        });
    }
    if let Some(code) = tlog.failed_code().filter(|c| {
        PENDING_TLOG_CODES.contains(c) || (tlog.enforced.is_some() && c.log_unreachable())
    }) {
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
            pq_key_fingerprint: stmt.pq_key.as_ref().map(|k| k.key_fingerprint.clone()),
            identity: baseline.as_ref().and_then(|b| b.identity),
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

    fn own_statement(pq: Option<&str>) -> Statement {
        Statement {
            account_id: "acct".to_owned(),
            address: "nora@thelemail.test".to_owned(),
            issued_at: "2026-12-01T00:00:00Z".to_owned(),
            key_algorithm: "openpgp-curve25519-v6".to_owned(),
            key_fingerprint: "ab".repeat(32),
            key_transitions: Vec::new(),
            pq_key: pq.map(|fp| ScopedKey {
                key_algorithm: "openpgp-mldsa65-mlkem768-v6".to_owned(),
                key_fingerprint: fp.to_owned(),
                key_transitions: Vec::new(),
            }),
            signing_key_fingerprint: "12".repeat(32),
            version: 3,
        }
    }

    fn own_code(
        conn: &Connection,
        listed: Option<&str>,
        local: Option<&str>,
    ) -> Option<DirectoryCode> {
        let external = "ab".repeat(32);
        let expected = OwnKey {
            account_id: "acct",
            key_fingerprint: &external,
            pq_key_fingerprint: local,
        };
        match settle_own(
            conn,
            own_statement(listed),
            expected,
            &TlogCheck::not_configured(),
            1,
        )
        .expect("settled")
        {
            OwnStatement::Unverified { code, .. } => Some(code),
            _ => None,
        }
    }

    #[test]
    fn the_own_statement_must_carry_the_post_quantum_key_this_device_holds() {
        let conn = Connection::open_in_memory().unwrap();
        thelemail_store::migrations::migrate(&conn).unwrap();
        let pq = "cd".repeat(32);
        let other = "ef".repeat(32);
        assert_eq!(
            own_code(&conn, Some(&other), Some(&pq)),
            Some(DirectoryCode::PqKeyChanged)
        );
        assert_eq!(
            own_code(&conn, Some(&pq), None),
            Some(DirectoryCode::PqKeyChanged)
        );
        assert_eq!(
            own_code(&conn, None, Some(&pq)),
            Some(DirectoryCode::PqKeyRemoved)
        );
        assert_eq!(own_code(&conn, Some(&pq), Some(&pq)), None);
        assert_eq!(
            own_code(&conn, None, None),
            Some(DirectoryCode::PqKeyRemoved),
            "a statement that drops a post-quantum key seen before is refused"
        );
    }

    #[test]
    fn a_post_quantum_key_seen_on_another_own_address_is_still_required() {
        let conn = Connection::open_in_memory().unwrap();
        thelemail_store::migrations::migrate(&conn).unwrap();
        upsert_seen(
            &conn,
            Pins::Own,
            &SeenRecord {
                address: "nora@temail.test".to_owned(),
                version: 2,
                key_fingerprint: "ab".repeat(32),
                account_id: Some("acct".to_owned()),
                first_seen_at: 1,
                last_seen_at: 1,
                pq_key_fingerprint: Some("cd".repeat(32)),
                identity: None,
            },
        )
        .unwrap();
        assert_eq!(
            own_code(&conn, None, None),
            Some(DirectoryCode::PqKeyRemoved)
        );
    }

    #[test]
    fn a_classical_account_verifies_without_a_post_quantum_key() {
        let conn = Connection::open_in_memory().unwrap();
        thelemail_store::migrations::migrate(&conn).unwrap();
        assert_eq!(own_code(&conn, None, None), None);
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
