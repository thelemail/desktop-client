use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::Value;
use thelemail_api::Net;
use thelemail_store::tlog::{LogState, put_state, state};
use thelemail_trust::tlog::{self as ffi, Op, Request, Response, State, Tile};

use super::Unreachable;
use super::codes::{Details, DirectoryCode, Refusal, TlogCheck, TlogOutcome};
use super::roots::{directory_root, tlog_policy};
use crate::Core;
use crate::api::directory::log_records;
use crate::api::keys::head_publications;
use crate::api::{Api, Auth};
use crate::mirror::Mirror;

pub const SYNC_EVERY: Duration = Duration::from_secs(300);
pub const SEND_LOG_AGE: Duration = Duration::from_secs(30);
const TILES_AT_ONCE: usize = 8;
const LOG_MISBEHAVED: [&str; 3] = [
    "tlog_checkpoint_conflict",
    "tlog_consistency_invalid",
    "tlog_tree_rolled_back",
];
const NEEDS_SYNC: [&str; 3] = [
    ffi::INDEX_UNAVAILABLE,
    "tlog_checkpoint_stale",
    "tlog_checkpoint_behind",
];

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

pub fn policy() -> Option<Policy> {
    Policy::parse(tlog_policy())
}

#[derive(Clone, Copy)]
pub struct Access<'a> {
    pub net: &'a Net,
    pub auth: &'a Auth,
    pub mirror: &'a Mirror,
    pub account_id: &'a str,
}

impl<'a> Access<'a> {
    pub fn of(core: &'a Core, account_id: &'a str) -> Self {
        Self {
            net: core.net(),
            auth: core.auth(),
            mirror: core.mirror(),
            account_id,
        }
    }

    pub fn api(&self) -> Api<'a> {
        Api::new(self.net, self.auth)
    }

    fn accepted(&self, origin: &str) -> Result<Option<LogState>, Trouble> {
        self.mirror
            .with_conn(self.account_id, |conn| {
                state(conn, origin).map_err(|e| e.to_string())
            })
            .map(|s| s.filter(|s| s.root_hash.len() == 32 && s.tree_size >= 1))
            .map_err(|_| Trouble::Store)
    }

    fn accept(&self, next: &LogState) -> Result<(), Trouble> {
        self.mirror
            .with_conn(self.account_id, |conn| {
                put_state(conn, next).map_err(|e| e.to_string())
            })
            .map_err(|_| Trouble::Store)
    }
}

#[derive(Debug, Clone)]
pub enum Trouble {
    Log(Box<Response>),
    Store,
}

impl Trouble {
    fn unavailable(detail: impl std::fmt::Display) -> Self {
        Self::Log(Box::new(Response::unavailable(detail)))
    }

    fn code(&self) -> &str {
        match self {
            Self::Log(r) => &r.code,
            Self::Store => "",
        }
    }
}

pub struct Logged {
    pub label: String,
    pub statement: String,
    pub proof: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct LoggedHead {
    pub head: Option<String>,
    pub record: Option<String>,
    pub signature: Option<String>,
    pub proof: Option<String>,
    pub label_proof: Option<String>,
}

type Synced = Arc<tokio::sync::Mutex<Option<(Instant, Result<(), Trouble>)>>>;

pub struct Log {
    policy: OnceLock<Policy>,
    path: PathBuf,
    opened: tokio::sync::Mutex<bool>,
    writing: tokio::sync::Mutex<()>,
    synced: Mutex<HashMap<String, Synced>>,
}

fn now_unix() -> i64 {
    super::now_millis() / 1_000
}

async fn call(request: Request) -> Result<Response, Trouble> {
    tokio::task::spawn_blocking(move || ffi::run(&request))
        .await
        .map_err(Trouble::unavailable)?
        .map_err(Trouble::unavailable)
}

async fn done(request: Request) -> Result<Response, Trouble> {
    let out = call(request).await?;
    if out.ok() {
        Ok(out)
    } else {
        Err(Trouble::Log(Box::new(out)))
    }
}

async fn tile(net: &Net, tile: &Tile) -> Result<String, Trouble> {
    let mut served = net
        .fetch_log(&tile.path)
        .await
        .map_err(Trouble::unavailable)?;
    if let (None, Some(full)) = (&served, &tile.full_path) {
        served = net.fetch_log(full).await.map_err(Trouble::unavailable)?;
    }
    served
        .map(|bytes| STANDARD.encode(bytes))
        .ok_or_else(|| Trouble::unavailable("log tile is missing"))
}

impl Log {
    pub fn new(policy: Option<Policy>, path: PathBuf) -> Self {
        let log = Self {
            policy: OnceLock::new(),
            path,
            opened: tokio::sync::Mutex::new(false),
            writing: tokio::sync::Mutex::new(()),
            synced: Mutex::default(),
        };
        if let Some(policy) = policy {
            let _ = log.policy.set(policy);
        }
        log
    }

    pub fn policy(&self) -> Option<&Policy> {
        self.policy.get()
    }

    #[cfg(test)]
    pub(crate) fn follow(&self, policy: Policy) {
        let _ = self.policy.set(policy);
    }

    fn request(&self, op: Op, policy: &Policy) -> Request {
        Request {
            op,
            path: self.path.to_string_lossy().into_owned(),
            now_unix: now_unix(),
            policy: Some(policy.log.clone()),
            ..Request::default()
        }
    }

    async fn open(&self, policy: &Policy) -> Result<(), Trouble> {
        let mut opened = self.opened.lock().await;
        if *opened {
            return Ok(());
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(Trouble::unavailable)?;
        }
        done(self.request(Op::Open, policy)).await?;
        *opened = true;
        Ok(())
    }

    pub async fn reopen(&self) {
        let _writing = self.writing.lock().await;
        *self.opened.lock().await = false;
    }

    pub async fn sync(&self, at: Access<'_>, max_age: Duration) -> Result<(), Trouble> {
        let Some(policy) = self.policy() else {
            return Ok(());
        };
        let asked = Instant::now();
        let slot = self
            .synced
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(at.account_id.to_owned())
            .or_default()
            .clone();
        let mut last = slot.lock().await;
        match last.as_ref() {
            Some((when, result)) if *when >= asked => return result.clone(),
            Some((when, Ok(()))) if when.elapsed() < max_age => return Ok(()),
            _ => {}
        }
        let _writing = self.writing.lock().await;
        let mut result = self.update(policy, at).await;
        if result
            .as_ref()
            .is_err_and(|t| t.code() == ffi::INDEX_UNAVAILABLE)
        {
            result = self.update(policy, at).await;
        }
        *last = Some((Instant::now(), result.clone()));
        result
    }

    async fn update(&self, policy: &Policy, at: Access<'_>) -> Result<(), Trouble> {
        self.open(policy).await?;
        let accepted = at.accepted(&policy.origin)?;
        let signed = at
            .net
            .fetch_log("checkpoint")
            .await
            .map_err(Trouble::unavailable)?
            .and_then(|raw| String::from_utf8(raw).ok())
            .ok_or_else(|| Trouble::unavailable("log checkpoint is missing"))?;
        let plan = done(Request {
            checkpoint: Some(signed),
            previous: accepted.map(|s| State {
                tree_size: s.tree_size,
                root_hash: STANDARD.encode(&s.root_hash),
            }),
            ..self.request(Op::Plan, policy)
        })
        .await?;
        let mut applied = None;
        if plan.tiles.is_empty() {
            applied = Some(done(self.request(Op::Apply, policy)).await?);
        }
        for batch in plan.tiles.chunks(TILES_AT_ONCE) {
            let bundles =
                futures_util::future::try_join_all(batch.iter().map(|t| tile(at.net, t))).await?;
            applied = Some(
                done(Request {
                    bundles,
                    ..self.request(Op::Apply, policy)
                })
                .await?,
            );
        }
        let next = applied
            .and_then(|a| a.state)
            .and_then(|s| {
                Some(LogState {
                    origin: policy.origin.clone(),
                    tree_size: s.tree_size,
                    root_hash: STANDARD.decode(&s.root_hash).ok()?,
                    updated_at: super::now_millis(),
                })
            })
            .ok_or_else(|| Trouble::unavailable("the log index returned no state"))?;
        at.accept(&next)
    }

    async fn fresh(
        &self,
        policy: &Policy,
        at: Access<'_>,
        request: &Request,
    ) -> Result<Response, Trouble> {
        let synced = self.sync(at, SYNC_EVERY).await;
        match &synced {
            Err(Trouble::Store) => return Err(Trouble::Store),
            Err(t) if LOG_MISBEHAVED.contains(&t.code()) => return Err(t.clone()),
            _ => {}
        }
        self.open(policy).await?;
        let out = call(request.clone()).await?;
        if out.code == DirectoryCode::TlogProofMissing.as_str() {
            synced?;
        }
        if !NEEDS_SYNC.contains(&out.code.as_str()) {
            return Ok(out);
        }
        self.sync(at, Duration::ZERO).await?;
        call(Request {
            now_unix: now_unix(),
            ..request.clone()
        })
        .await
    }

    async fn run<F>(
        &self,
        policy: &Policy,
        at: Access<'_>,
        mut request: Request,
        records: F,
    ) -> Result<Response, Unreachable>
    where
        F: Future<Output = Result<Vec<Value>, crate::api::ApiError>>,
    {
        request.signing_key = directory_root().map(|r| r.armored.clone());
        let steps = async {
            let out = self.fresh(policy, at, &request).await?;
            if !out.records_needed {
                return Ok(out);
            }
            request.records = records.await.map_err(Trouble::unavailable)?;
            let out = self.fresh(policy, at, &request).await?;
            if out.records_needed {
                return Err(Trouble::unavailable("log records were not loaded"));
            }
            Ok(out)
        };
        match steps.await {
            Ok(out) => Ok(out),
            Err(Trouble::Log(out)) => Ok(*out),
            Err(Trouble::Store) => Err(Unreachable::Store),
        }
    }

    pub async fn check(&self, at: Access<'_>, input: Logged) -> Result<TlogCheck, Unreachable> {
        let Some(policy) = self.policy() else {
            return Ok(TlogCheck::not_configured());
        };
        let label = input.label.clone();
        let request = Request {
            label: Some(input.label),
            statement: Some(input.statement),
            tlog_proof: input.proof,
            ..self.request(Op::Check, policy)
        };
        let records = log_records(at.api(), at.account_id, &label);
        let out = self.run(policy, at, request, records).await?;
        if out.ok()
            && let Some(outcome) = verified(policy, &out)
        {
            return Ok(TlogCheck {
                outcome,
                enforced: None,
            });
        }
        let code = DirectoryCode::from_log(&out.code);
        let accepted = at
            .accepted(&policy.origin)
            .ok()
            .flatten()
            .map(|s| s.tree_size);
        Ok(failed(
            policy,
            code,
            details(code, &out, policy, &label, accepted),
        ))
    }

    pub async fn check_head(&self, at: Access<'_>, input: LoggedHead) -> Result<(), DirectoryCode> {
        let Some(policy) = self.policy() else {
            return Ok(());
        };
        let request = Request {
            account_id: Some(at.account_id.to_owned()),
            head: input.head,
            statement: input.record,
            signature: input.signature,
            tlog_proof: input.proof,
            vrf_proof: input.label_proof,
            ..self.request(Op::Head, policy)
        };
        let records = head_publications(at.api(), at.account_id);
        let out = self
            .run(policy, at, request, records)
            .await
            .map_err(|_| DirectoryCode::TlogIndexUnavailable)?;
        if out.ok() {
            return Ok(());
        }
        let code = DirectoryCode::from_log(&out.code);
        tracing::warn!(code = code.as_str(), detail = ?out.detail, "account head was not confirmed by the log");
        match policy.mode {
            Mode::Enforce => Err(code),
            Mode::Monitor => Ok(()),
        }
    }
}

pub async fn keep_synced(core: Arc<Core>, account_id: String) {
    loop {
        if let Err(t) = core
            .log()
            .sync(
                Access::of(&core, &account_id),
                SYNC_EVERY - Duration::from_secs(1),
            )
            .await
        {
            tracing::warn!("key log: sync for {account_id} failed: {t:?}");
        }
        tokio::time::sleep(SYNC_EVERY).await;
    }
}

fn details(
    code: DirectoryCode,
    out: &Response,
    policy: &Policy,
    label: &str,
    accepted: Option<u64>,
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
        DirectoryCode::TlogCheckpointStale | DirectoryCode::TlogClockBehind => Details {
            cosignature_timestamp: out.cosignature_timestamp,
            ..witnesses(base)
        },
        DirectoryCode::TlogVrfInvalid => Details {
            requested_address: Some(label.to_owned()),
            ..base
        },
        DirectoryCode::TlogNotCurrent
        | DirectoryCode::TlogRecordsIncomplete
        | DirectoryCode::TlogEquivocation
        | DirectoryCode::TlogRecordUnknown => Details {
            tree_size: out.tree_size,
            leaf_index: out.leaf_index,
            ..base
        },
        DirectoryCode::TlogCheckpointConflict
        | DirectoryCode::TlogConsistencyUnavailable
        | DirectoryCode::TlogConsistencyInvalid
        | DirectoryCode::TlogTreeRolledBack => Details {
            tree_size: out.tree_size,
            previous_tree_size: accepted,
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
}
