use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;
use serde_json::Value;
use thelemail_store::tlog::{LogState, put_state, state};
use thelemail_trust::tlog::{self as ffi, Consistency, Request, Response, State};

use super::Unreachable;
use super::codes::{Details, DirectoryCode, Refusal, TlogCheck, TlogOutcome};
use super::roots::tlog_policy;
use crate::Core;
use crate::api::ApiError;
use crate::api::directory::ConsistencyProof;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Monitor,
    Enforce,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Policy {
    pub origin: String,
    pub witness_threshold: i64,
    pub mode: Mode,
    pub log: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shape {
    origin: String,
    log_verifier_key: String,
    vrf_public_key: String,
    witness_verifier_keys: Option<Vec<String>>,
    witness_threshold: i64,
    max_cosignature_age_seconds: i64,
    mode: String,
}

impl Policy {
    pub fn parse(text: &str) -> Option<Self> {
        let mut log: Value = serde_json::from_str(text).ok()?;
        let shape: Shape = serde_json::from_value(log.clone()).ok()?;
        let mode = match shape.mode.as_str() {
            "monitor" => Mode::Monitor,
            "enforce" => Mode::Enforce,
            _ => return None,
        };
        if shape.origin.is_empty()
            || shape.log_verifier_key.is_empty()
            || shape.vrf_public_key.is_empty()
            || shape.max_cosignature_age_seconds <= 0
            || shape
                .witness_verifier_keys
                .as_ref()
                .is_some_and(|k| k.iter().any(String::is_empty))
        {
            return None;
        }
        log.as_object_mut()?.remove("mode");
        Some(Self {
            origin: shape.origin,
            witness_threshold: shape.witness_threshold,
            mode,
            log,
        })
    }
}

#[cfg(test)]
pub(crate) static TEST_POLICY: OnceLock<Policy> = OnceLock::new();

pub fn policy() -> Option<&'static Policy> {
    #[cfg(test)]
    if let Some(policy) = TEST_POLICY.get() {
        return Some(policy);
    }
    static POLICY: OnceLock<Option<Policy>> = OnceLock::new();
    POLICY.get_or_init(|| Policy::parse(tlog_policy())).as_ref()
}

pub struct Input<'a> {
    pub label: &'a str,
    pub statement: &'a [u8],
    pub proof: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    Done {
        check: Box<TlogCheck>,
        save: Option<LogState>,
    },
    Refetch {
        since: u64,
    },
}

fn usable(stored: Option<&LogState>) -> Option<&LogState> {
    stored.filter(|s| s.root_hash.len() == 32 && s.tree_size >= 1)
}

fn b64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn unb64(text: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(text).ok()
}

fn as_ffi(c: &ConsistencyProof) -> Consistency {
    Consistency {
        from_size: c.from_size,
        to_size: c.to_size,
        hashes: c.hashes.clone(),
    }
}

fn details(
    code: DirectoryCode,
    out: &Response,
    policy: &Policy,
    label: &str,
    stored: Option<&LogState>,
) -> Details {
    let origin = Some(policy.origin.clone());
    let witnesses = |d: Details| Details {
        tree_size: out.tree_size,
        valid_witness_count: Some(out.valid_witness_count),
        witness_threshold: Some(out.witness_threshold),
        ..d
    };
    let base = Details {
        log_origin: origin.clone(),
        ..Details::default()
    };
    match code {
        DirectoryCode::TlogCheckpointUnverified => match out.origin.as_deref() {
            Some(served) if served != policy.origin => Details {
                log_origin: Some(served.to_owned()),
                ..Details::default()
            },
            _ => Details {
                tree_size: out.tree_size,
                ..base
            },
        },
        DirectoryCode::TlogPolicyInvalid => Details {
            witness_threshold: u64::try_from(policy.witness_threshold).ok(),
            ..base
        },
        DirectoryCode::TlogWitnessPolicyUnmet => witnesses(base),
        DirectoryCode::TlogCheckpointStale => Details {
            cosignature_timestamp: out.cosignature_timestamp,
            ..witnesses(base)
        },
        DirectoryCode::TlogVrfInvalid => Details {
            requested_address: Some(label.to_owned()),
            ..base
        },
        DirectoryCode::TlogInclusionInvalid => Details {
            tree_size: out.tree_size,
            leaf_index: out.leaf_index,
            ..base
        },
        DirectoryCode::TlogCheckpointConflict
        | DirectoryCode::TlogConsistencyUnavailable
        | DirectoryCode::TlogConsistencyInvalid
        | DirectoryCode::TlogTreeRolledBack => Details {
            tree_size: out.tree_size,
            previous_tree_size: stored.map(|s| s.tree_size),
            ..base
        },
        _ => base,
    }
}

fn failed(policy: &Policy, code: DirectoryCode, details: Details) -> TlogCheck {
    TlogCheck {
        outcome: TlogOutcome::Failed {
            code,
            details: Box::new(details.clone()),
        },
        enforced: (policy.mode == Mode::Enforce).then(|| Refusal::new(code, details)),
    }
}

fn malformed(policy: &Policy) -> TlogCheck {
    failed(
        policy,
        DirectoryCode::TlogProofMalformed,
        Details {
            log_origin: Some(policy.origin.clone()),
            ..Details::default()
        },
    )
}

fn verified(policy: &Policy, out: &Response) -> Option<TlogOutcome> {
    Some(TlogOutcome::Verified {
        origin: policy.origin.clone(),
        tree_size: out.tree_size?,
        leaf_index: out.leaf_index?,
        valid_witness_count: out.valid_witness_count,
        witness_threshold: out.witness_threshold,
        cosignature_timestamp: out.cosignature_timestamp.filter(|t| *t > 0),
    })
}

pub fn attempt(
    policy: &Policy,
    input: &Input<'_>,
    stored: Option<&LogState>,
    consistency: Option<&ConsistencyProof>,
    may_refetch: bool,
    now_millis: i64,
    clock: Option<i64>,
) -> Attempt {
    let done = |check| Attempt::Done {
        check: Box::new(check),
        save: None,
    };
    let stored = usable(stored);
    let Ok(statement) = std::str::from_utf8(input.statement) else {
        return done(malformed(policy));
    };
    let previous = stored.map(|s| State {
        tree_size: s.tree_size,
        root_hash: b64(&s.root_hash),
    });
    let consistency = consistency.map(as_ffi);
    let request = Request {
        address: input.label,
        statement,
        tlog_proof: input.proof.unwrap_or_default(),
        previous: previous.as_ref(),
        consistency: consistency.as_ref(),
        policy: Some(&policy.log),
        now_unix: clock,
    };
    let Ok(out) = ffi::verify(&request) else {
        return done(malformed(policy));
    };
    if out.ok() || out.code == ffi::CHECKPOINT_BEHIND {
        let Some(outcome) = verified(policy, &out) else {
            return done(malformed(policy));
        };
        let save = if out.ok() && out.state_advance {
            let Some(root) = out.root_hash.as_deref().and_then(unb64) else {
                return done(malformed(policy));
            };
            Some(LogState {
                origin: policy.origin.clone(),
                tree_size: out.tree_size.unwrap_or_default(),
                root_hash: root,
                updated_at: now_millis,
            })
        } else {
            None
        };
        return Attempt::Done {
            check: Box::new(TlogCheck {
                outcome,
                enforced: None,
            }),
            save,
        };
    }
    let code = DirectoryCode::parse(&out.code)
        .filter(|c| c.as_str().starts_with("tlog_") && *c != DirectoryCode::TlogPending)
        .unwrap_or(DirectoryCode::TlogProofMalformed);
    if let Some(s) =
        stored.filter(|_| may_refetch && code == DirectoryCode::TlogConsistencyUnavailable)
    {
        return Attempt::Refetch { since: s.tree_size };
    }
    let details = details(code, &out, policy, input.label, stored);
    done(failed(policy, code, details))
}

fn lock(account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    locks.entry(account_id.to_owned()).or_default().clone()
}

pub struct Owned {
    pub label: String,
    pub statement: Vec<u8>,
    pub proof: Option<String>,
    pub consistency: Option<ConsistencyProof>,
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Unreachable> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Unreachable::Verifier)
}

pub async fn check<F, Fut>(
    core: &Arc<Core>,
    account_id: &str,
    input: Owned,
    refetch: F,
) -> Result<TlogCheck, Unreachable>
where
    F: FnOnce(u64) -> Fut,
    Fut: Future<Output = Result<Option<ConsistencyProof>, ApiError>>,
{
    let Some(policy) = policy() else {
        return Ok(TlogCheck::not_configured());
    };
    let guard = lock(account_id);
    let _held = guard.lock().await;
    let (c, id, origin) = (core.clone(), account_id.to_owned(), policy.origin.clone());
    let stored = blocking(move || {
        c.mirror()
            .with_conn(&id, |conn| state(conn, &origin).map_err(|e| e.to_string()))
    })
    .await?
    .map_err(|_| Unreachable::Store)?;
    let input = Arc::new(input);
    let run = |consistency: Option<ConsistencyProof>, may_refetch: bool| {
        let (input, stored) = (input.clone(), stored.clone());
        blocking(move || {
            let borrowed = Input {
                label: &input.label,
                statement: &input.statement,
                proof: input.proof.as_deref(),
            };
            attempt(
                policy,
                &borrowed,
                stored.as_ref(),
                consistency.as_ref().or(input.consistency.as_ref()),
                may_refetch,
                super::now_millis(),
                None,
            )
        })
    };
    let mut step = run(None, true).await?;
    if let Attempt::Refetch { since } = step {
        let fresh = refetch(since).await.map_err(Unreachable::Api)?;
        step = run(fresh, false).await?;
    }
    let Attempt::Done { check, save } = step else {
        return Err(Unreachable::Verifier);
    };
    if let Some(next) = save {
        let (c, id) = (core.clone(), account_id.to_owned());
        blocking(move || {
            c.mirror().with_conn(&id, |conn| {
                put_state(conn, &next).map_err(|e| e.to_string())
            })
        })
        .await?
        .map_err(|_| Unreachable::Store)?;
    }
    Ok(*check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::roots::TLOG_POLICY;

    fn trust_dir() -> std::path::PathBuf {
        let out = std::process::Command::new(std::env::var("GO").unwrap_or_else(|_| "go".into()))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../trust"))
            .args(["list", "-m", "-f", "{{.Dir}}", "github.com/thelemail/trust"])
            .output()
            .expect("go list");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("utf-8").trim().into()
    }

    #[test]
    fn the_embedded_policy_is_the_one_trust_enforces() {
        let compiled: Value = serde_json::from_slice(
            &std::fs::read(trust_dir().join("tlog/production-policy.json")).expect("policy"),
        )
        .expect("json");
        let embedded = Policy::parse(TLOG_POLICY).expect("embedded policy");
        assert_eq!(embedded.log, compiled);
        assert_eq!(embedded.mode, Mode::Enforce);
        assert_eq!(embedded.origin, "thelemail.com/keys");
    }

    #[test]
    fn a_policy_without_a_known_mode_is_refused() {
        let mut v: Value = serde_json::from_str(TLOG_POLICY).expect("json");
        v["mode"] = "audit".into();
        assert_eq!(Policy::parse(&v.to_string()), None);
        v.as_object_mut().expect("object").remove("mode");
        assert_eq!(Policy::parse(&v.to_string()), None);
        v["mode"] = "monitor".into();
        assert_eq!(
            Policy::parse(&v.to_string()).map(|p| p.mode),
            Some(Mode::Monitor)
        );
        v["maxCosignatureAgeSeconds"] = 0.into();
        assert_eq!(Policy::parse(&v.to_string()), None);
    }

    #[test]
    fn an_unreadable_stored_root_counts_as_no_state() {
        let bad = LogState {
            origin: "thelemail.com/keys".into(),
            tree_size: 4,
            root_hash: vec![1; 31],
            updated_at: 0,
        };
        assert_eq!(usable(Some(&bad)), None);
        let empty = LogState {
            tree_size: 0,
            root_hash: vec![1; 32],
            ..bad.clone()
        };
        assert_eq!(usable(Some(&empty)), None);
        let good = LogState {
            root_hash: vec![1; 32],
            ..bad
        };
        assert_eq!(usable(Some(&good)), Some(&good));
    }

    #[test]
    fn a_statement_that_is_not_utf8_fails_closed() {
        let policy = Policy::parse(TLOG_POLICY).expect("policy");
        let input = Input {
            label: "nora@thelemail.test",
            statement: &[0xff, 0xfe],
            proof: Some("c2sp.org/tlog-proof@v1\n"),
        };
        let Attempt::Done { check, save } = attempt(&policy, &input, None, None, true, 0, None)
        else {
            panic!("refetch");
        };
        assert_eq!(save, None);
        assert_eq!(check.failed_code(), Some(DirectoryCode::TlogProofMalformed));
        assert!(check.enforced.is_some());
    }
}
