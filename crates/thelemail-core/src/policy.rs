use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thelemail_api::{Net, TransportError};
use thelemail_trust::policy::{
    self as ffi, Failure, Level, Marks, Opening, Progress, Status, TRUST_RESET, UNAVAILABLE,
};

use crate::directory::roots;
use crate::keychain::{self, Read};
use crate::{Core, CoreEvent};

const REFRESH_EVERY_SECS: i64 = 6 * 60 * 60;
const RETRY_EVERY_SECS: i64 = 15 * 60;
const TICK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub domain: String,
    pub marks: Marks,
}

pub trait Keeper: Send + Sync {
    fn load(&self) -> Result<Option<Kept>, String>;
    fn save(&self, kept: &Kept) -> Result<(), String>;
}

pub struct Keychain;

impl Keeper for Keychain {
    fn load(&self) -> Result<Option<Kept>, String> {
        match keychain::policy_marks() {
            Read::Found(value) => serde_json::from_str(&value)
                .map(Some)
                .map_err(|e| e.to_string()),
            Read::NotPresent => Ok(None),
            Read::Failed(err) => Err(err),
        }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let value = serde_json::to_string(kept).map_err(|e| e.to_string())?;
        keychain::put_policy_marks(&value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Off,
    Closed,
    NeedsReset,
    At(Level),
}

impl Standing {
    pub fn sends_allowed(self) -> bool {
        matches!(
            self,
            Self::Off | Self::At(Level::Current | Level::KeysPaused)
        )
    }

    pub fn key_changes_allowed(self) -> bool {
        matches!(self, Self::Off | Self::At(Level::Current))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the security policy is not current")]
pub struct Paused;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trouble {
    Offline,
    Failed(String),
}

#[derive(Debug, Default)]
struct Timing {
    refreshed: Option<i64>,
    tried: Option<i64>,
}

impl Timing {
    fn due(&self, now: i64) -> bool {
        let passed = |at: Option<i64>, every: i64| at.is_none_or(|t| now < t || now - t >= every);
        passed(self.refreshed, REFRESH_EVERY_SECS) && passed(self.tried, RETRY_EVERY_SECS)
    }
}

pub struct Policy {
    file: PathBuf,
    anchor: Option<Value>,
    now_unix: i64,
    keeper: Box<dyn Keeper>,
    standing: Mutex<Standing>,
    kept: Mutex<Option<Kept>>,
    timing: Mutex<Timing>,
    working: tokio::sync::Mutex<()>,
}

fn now_unix() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn held<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Policy {
    pub fn new(
        file: PathBuf,
        anchor: Option<Value>,
        keeper: Box<dyn Keeper>,
        now_unix: i64,
    ) -> Self {
        let policy = Self {
            file,
            anchor,
            now_unix,
            keeper,
            standing: Mutex::new(Standing::Closed),
            kept: Mutex::default(),
            timing: Mutex::default(),
            working: tokio::sync::Mutex::default(),
        };
        policy.open();
        policy
    }

    #[cfg(test)]
    pub(crate) fn off() -> Self {
        let policy = Self {
            file: PathBuf::new(),
            anchor: None,
            now_unix: 0,
            keeper: Box::new(Keychain),
            standing: Mutex::new(Standing::Off),
            kept: Mutex::default(),
            timing: Mutex::default(),
            working: tokio::sync::Mutex::default(),
        };
        roots::follow(&[]);
        policy
    }

    #[cfg(test)]
    pub(crate) fn hold(&self, standing: Standing) {
        *held(&self.standing) = standing;
    }

    fn opening(&self, kept: Option<Kept>) -> Opening {
        let (domain, marks) = kept.map(|k| (k.domain, k.marks)).unzip();
        Opening {
            file: self.file.to_string_lossy().into_owned(),
            marks,
            domain: domain.unwrap_or_default(),
            anchor: self.anchor.clone(),
            now_unix: self.now_unix,
        }
    }

    fn open(&self) {
        let opened = match self.keeper.load() {
            Ok(kept) => {
                held(&self.kept).clone_from(&kept);
                self.prepare().and_then(|()| ffi::open(&self.opening(kept)))
            }
            Err(err) => Err(Failure::Bridge(format!("kept versions: {err}"))),
        };
        self.opened(opened);
    }

    fn prepare(&self) -> Result<(), Failure> {
        self.file.parent().map_or(Ok(()), |dir| {
            std::fs::create_dir_all(dir).map_err(|e| Failure::Bridge(e.to_string()))
        })
    }

    fn opened(&self, opened: Result<Status, Failure>) {
        let standing = match opened {
            Ok(status) => {
                self.adopt(&status);
                return;
            }
            Err(err) if err.code() == UNAVAILABLE => Standing::Off,
            Err(err) if err.code() == TRUST_RESET => Standing::NeedsReset,
            Err(err) => {
                tracing::error!("policy: cannot open the store: {err}");
                Standing::Closed
            }
        };
        *held(&self.standing) = standing;
    }

    fn adopt(&self, status: &Status) {
        roots::follow(status.directory_keys.as_deref().unwrap_or_default());
        *held(&self.standing) = Standing::At(status.level);
        if status.marks == Marks::default() {
            return;
        }
        let next = Kept {
            domain: status.domain.clone(),
            marks: status.marks.clone(),
        };
        let mut kept = held(&self.kept);
        if kept.as_ref() == Some(&next) {
            return;
        }
        match self.keeper.save(&next) {
            Ok(()) => *kept = Some(next),
            Err(err) => tracing::warn!("policy: the accepted versions were not kept: {err}"),
        }
    }

    pub fn standing(&self) -> Standing {
        let standing = *held(&self.standing);
        let Standing::At(_) = standing else {
            return standing;
        };
        match ffi::status() {
            Ok(status) => {
                let now = Standing::At(status.level);
                *held(&self.standing) = now;
                now
            }
            Err(err) => {
                tracing::error!("policy: no status: {err}");
                Standing::Closed
            }
        }
    }

    pub fn version(&self) -> i64 {
        held(&self.kept)
            .as_ref()
            .map_or(0, |k| k.marks.policy_version)
    }

    pub async fn refresh(&self, net: &Net) -> Result<(), Trouble> {
        let asked = now_unix();
        let _working = self.working.lock().await;
        if held(&self.timing).refreshed.is_some_and(|at| at >= asked) {
            return Ok(());
        }
        if self.standing() == Standing::Closed {
            self.open();
        }
        if !matches!(self.standing(), Standing::At(_)) {
            return Ok(());
        }
        held(&self.timing).tried = Some(now_unix());
        let result = self.update(net).await;
        match &result {
            Ok(()) => held(&self.timing).refreshed = Some(now_unix()),
            Err(Trouble::Offline) => tracing::info!("policy: the server was not reached"),
            Err(Trouble::Failed(err)) => tracing::warn!("policy: refresh refused: {err}"),
        }
        if let Ok(status) = ffi::status() {
            self.adopt(&status);
        }
        result
    }

    async fn update(&self, net: &Net) -> Result<(), Trouble> {
        let mut step = run(ffi::begin).await?;
        while let Some(wanted) = step.next {
            let served = net
                .fetch_policy(&wanted.path, wanted.max_bytes)
                .await
                .map_err(|err| match err {
                    TransportError::ResponseTooLarge => {
                        Trouble::Failed(format!("{}: {} is too large", ffi::MALFORMED, wanted.path))
                    }
                    _ => Trouble::Offline,
                })?;
            step = run(move || match served {
                Some(body) => ffi::receive(&wanted.path, &body),
                None => ffi::not_found(&wanted.path),
            })
            .await?;
        }
        Ok(())
    }

    pub fn accept_reset(&self) {
        if *held(&self.standing) == Standing::NeedsReset {
            *held(&self.kept) = None;
            *held(&self.timing) = Timing::default();
            self.opened(ffi::reset(&self.opening(None)));
        }
    }

    fn due(&self) -> bool {
        held(&self.timing).due(now_unix())
    }
}

async fn run(
    step: impl FnOnce() -> Result<Progress, Failure> + Send + 'static,
) -> Result<Progress, Trouble> {
    tokio::task::spawn_blocking(step)
        .await
        .map_err(|e| Trouble::Failed(e.to_string()))?
        .map_err(|e| Trouble::Failed(e.to_string()))
}

async fn refresh(core: &Core) {
    let (standing, version) = (core.policy().standing(), core.policy().version());
    let _ = core.policy().refresh(core.net()).await;
    if core.policy().version() != version {
        core.log().reopen().await;
    }
    if core.policy().standing() != standing {
        core.emit(CoreEvent::PolicyChanged);
    }
}

async fn guard(core: &Arc<Core>, allowed: fn(Standing) -> bool) -> Result<(), Paused> {
    let standing = core.policy().standing();
    if allowed(standing) {
        if !standing.key_changes_allowed() {
            let core = core.clone();
            tokio::spawn(async move { refresh(&core).await });
        }
        return Ok(());
    }
    refresh(core).await;
    if allowed(core.policy().standing()) {
        Ok(())
    } else {
        Err(Paused)
    }
}

pub async fn allow_send(core: &Arc<Core>) -> Result<(), Paused> {
    guard(core, Standing::sends_allowed).await
}

pub async fn allow_key_change(core: &Arc<Core>) -> Result<(), Paused> {
    guard(core, Standing::key_changes_allowed).await
}

pub async fn retry(core: Arc<Core>) {
    refresh(&core).await;
}

pub async fn accept_reset(core: Arc<Core>) {
    core.policy().accept_reset();
    refresh(&core).await;
    core.emit(CoreEvent::PolicyChanged);
}

pub async fn keep_refreshed(core: Arc<Core>) {
    let mut last = core.policy().standing();
    loop {
        if core.policy().due() {
            refresh(&core).await;
        }
        let now = core.policy().standing();
        if now != last {
            core.emit(CoreEvent::PolicyChanged);
            last = now;
        }
        tokio::time::sleep(TICK).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refresh_is_due_after_six_hours_and_retried_sooner() {
        let mut timing = Timing::default();
        assert!(timing.due(1_000));
        timing.tried = Some(1_000);
        assert!(!timing.due(1_000 + RETRY_EVERY_SECS - 1));
        assert!(timing.due(1_000 + RETRY_EVERY_SECS));
        timing.refreshed = Some(1_000);
        assert!(!timing.due(1_000 + REFRESH_EVERY_SECS - 1));
        assert!(timing.due(1_000 + REFRESH_EVERY_SECS));
        assert!(timing.due(10));
    }

    #[test]
    fn only_a_build_without_a_root_or_a_current_policy_changes_keys() {
        for (standing, sends, keys) in [
            (Standing::Off, true, true),
            (Standing::Closed, false, false),
            (Standing::NeedsReset, false, false),
            (Standing::At(Level::Current), true, true),
            (Standing::At(Level::KeysPaused), true, false),
            (Standing::At(Level::SendsPaused), false, false),
            (Standing::At(Level::Missing), false, false),
        ] {
            assert_eq!(standing.sends_allowed(), sends, "{standing:?}");
            assert_eq!(standing.key_changes_allowed(), keys, "{standing:?}");
        }
    }
}
