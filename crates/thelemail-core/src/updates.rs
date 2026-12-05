use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use thelemail_release::manifest::{Platform, Verified};

use manifest::{AcceptedStore, Endpoint, Refusal};

#[cfg(target_os = "macos")]
pub mod macos;
pub mod manifest;
#[cfg(any(target_os = "macos", windows))]
pub mod stage;
#[cfg(target_os = "macos")]
pub use macos as platform;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
pub mod windows;
#[cfg(windows)]
pub use windows as platform;

const CHECK_EVERY_SECS: i64 = 6 * 60 * 60;
const SNOOZE_SECS: i64 = 3 * 24 * 60 * 60;
const STALLED_AFTER_SECS: i64 = 14 * 24 * 60 * 60;
pub const NOTES_LIMIT: usize = 4000;
pub const AFTER_UPDATE_ARG: &str = "--after-update";

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_URL: &str = "https://github.com/thelemail/desktop-client/releases";
const STATE_FILE: &str = "updates.json";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateError {
    pub code: &'static str,
    pub detail: String,
}

impl UpdateError {
    pub fn new(code: &'static str, detail: impl ToString) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Persisted {
    #[serde(default)]
    snoozed_version: Option<String>,
    #[serde(default)]
    snoozed_until: Option<i64>,
    #[serde(default)]
    last_check: Option<i64>,
    #[serde(default)]
    last_failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manifest_clock: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manifest_contact: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    manifest_refused: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Refused(&'static str),
    Stalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Starting,
    Downloading { received: u64, total: u64 },
    Verifying,
}

impl Progress {
    pub fn percent(self) -> Option<u64> {
        match self {
            Self::Downloading { received, total } if total > 0 => {
                Some(received.min(total) * 100 / total)
            }
            _ => None,
        }
    }
}

pub fn throttled(report: &(dyn Fn(Progress) + Send + Sync)) -> impl FnMut(Progress) + Send + '_ {
    let mut last = None;
    move |progress| {
        if let Progress::Downloading { .. } = progress {
            let percent = progress.percent();
            if last == Some(percent) {
                return;
            }
            last = Some(percent);
        }
        report(progress);
    }
}

impl Persisted {
    fn hides(&self, version: &str, now: i64) -> bool {
        self.snoozed_version.as_deref() == Some(version)
            && self.snoozed_until.is_some_and(|until| now < until)
    }

    fn due(&self, now: i64) -> bool {
        self.last_check
            .is_none_or(|last| now < last || now - last >= CHECK_EVERY_SECS)
    }

    fn snooze(&mut self, version: &str, now: i64) {
        self.snoozed_version = Some(version.to_owned());
        self.snoozed_until = Some(now + SNOOZE_SECS);
    }

    fn stalled(&self) -> bool {
        match (self.manifest_clock, self.manifest_contact) {
            (Some(since), Some(contact)) => contact - since >= STALLED_AFTER_SECS,
            _ => false,
        }
    }

    fn manifest_checked(
        &mut self,
        refusal: Option<&manifest::Refusal>,
        now: i64,
    ) -> Option<Notice> {
        let Some(refusal) = refusal else {
            self.manifest_clock = Some(now);
            self.manifest_contact = Some(now);
            self.manifest_refused = None;
            return None;
        };
        if !refusal.reached_host() {
            return None;
        }
        self.manifest_clock.get_or_insert(now);
        self.manifest_contact = Some(now);
        if let manifest::Refusal::Integrity(code) = refusal
            && self.manifest_refused.as_deref() != Some(*code)
        {
            self.manifest_refused = Some((*code).to_owned());
            return Some(Notice::Refused(code));
        }
        None
    }
}

fn load(path: &Path) -> Persisted {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save(path: &Path, persisted: &Persisted) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(persisted).map_err(std::io::Error::other)?;
    let mut file = std::fs::File::create(&tmp)?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Available {
    pub version: String,
    pub notes: Option<String>,
    pub published_at: Option<String>,
    pub release_url: String,
}

impl Available {
    pub fn from_manifest(verified: &thelemail_release::manifest::Verified) -> Self {
        let manifest = &verified.manifest;
        Self {
            version: manifest.version.clone(),
            notes: manifest
                .notes
                .as_deref()
                .map(|notes| notes.chars().take(NOTES_LIMIT).collect()),
            published_at: Some(manifest.pub_date.clone()),
            release_url: release_url(&manifest.version),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub available: Available,
    platform: Platform,
}

impl Offer {
    pub fn from_manifest(verified: &Verified, current: &str) -> Option<Self> {
        let current = semver::Version::parse(current).ok()?;
        if verified.version <= current {
            return None;
        }
        let platform = verified
            .manifest
            .platforms
            .get(manifest::platform_key()?)?
            .clone();
        Some(Self {
            available: Available::from_manifest(verified),
            platform,
        })
    }
}

pub fn release_url(version: &str) -> String {
    format!("{RELEASES_URL}/tag/v{version}")
}

pub fn latest_release_url() -> String {
    format!("{RELEASES_URL}/latest")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub current_version: String,
    pub available: Option<Available>,
    pub snoozed: bool,
    pub last_check: Option<i64>,
    pub last_failure: Option<String>,
    pub installing: bool,
    pub blocked: Option<&'static str>,
    pub releases_url: String,
    pub check_stalled: bool,
    pub manifest_refused: Option<String>,
}

pub struct Updates {
    path: PathBuf,
    persisted: Mutex<Persisted>,
    offered: Mutex<Option<Offer>>,
    announced: Mutex<Option<String>>,
    stall_announced: AtomicBool,
    installing: AtomicBool,
}

impl Updates {
    pub fn new(dir: &Path) -> Self {
        let path = dir.join(STATE_FILE);
        Self {
            persisted: Mutex::new(load(&path)),
            path,
            offered: Mutex::default(),
            announced: Mutex::default(),
            stall_announced: AtomicBool::new(false),
            installing: AtomicBool::new(false),
        }
    }

    fn persisted(&self) -> Persisted {
        self.persisted.lock().expect("updates state").clone()
    }

    fn change(&self, f: impl FnOnce(&mut Persisted)) {
        let mut persisted = self.persisted.lock().expect("updates state");
        f(&mut persisted);
        if let Err(err) = save(&self.path, &persisted) {
            tracing::warn!("updates: saving state failed: {err}");
        }
    }

    fn offer(&self) -> Option<Offer> {
        self.offered.lock().expect("updates offer").clone()
    }

    fn offered(&self) -> Option<Available> {
        self.offer().map(|offer| offer.available)
    }

    pub fn due(&self) -> bool {
        !self.installing() && self.persisted().due(now_unix())
    }

    pub fn installing(&self) -> bool {
        self.installing.load(Ordering::SeqCst)
    }

    pub fn checked(&self, found: Option<Offer>) {
        let none = found.is_none();
        self.change(|p| {
            p.last_check = Some(now_unix());
            if none {
                p.last_failure = None;
            }
        });
        if !self.installing() {
            *self.offered.lock().expect("updates offer") = found;
        }
    }

    pub fn manifest_checked(&self, refusal: Option<&manifest::Refusal>) -> Option<Notice> {
        let now = now_unix();
        let mut notice = None;
        let mut stalled = false;
        self.change(|p| {
            notice = p.manifest_checked(refusal, now);
            stalled = p.stalled();
        });
        if !stalled {
            self.stall_announced.store(false, Ordering::SeqCst);
        }
        notice.or_else(|| {
            (stalled && !self.stall_announced.swap(true, Ordering::SeqCst))
                .then_some(Notice::Stalled)
        })
    }

    pub fn announcement(&self) -> Option<Available> {
        let update = self.offered()?;
        if self.persisted().hides(&update.version, now_unix()) {
            return None;
        }
        let mut announced = self.announced.lock().expect("updates announced");
        if announced.as_deref() == Some(update.version.as_str()) {
            return None;
        }
        *announced = Some(update.version.clone());
        Some(update)
    }

    pub fn snooze(&self, version: &str) {
        self.change(|p| p.snooze(version, now_unix()));
        *self.announced.lock().expect("updates announced") = None;
    }

    pub fn begin_install(&self, version: &str) -> Result<Offer, UpdateError> {
        if self.installing.swap(true, Ordering::SeqCst) {
            return Err(UpdateError::new("busy", "an update is already installing"));
        }
        self.change(|p| p.last_failure = None);
        match self.offer().filter(|u| u.available.version == version) {
            Some(update) => Ok(update),
            None => {
                self.installing.store(false, Ordering::SeqCst);
                Err(UpdateError::new(
                    "stale",
                    "this version is no longer offered",
                ))
            }
        }
    }

    pub fn install_failed(&self, err: &UpdateError) {
        self.change(|p| p.last_failure = Some(err.code.to_owned()));
        self.installing.store(false, Ordering::SeqCst);
    }

    pub fn abandon(&self) {
        self.installing.store(false, Ordering::SeqCst);
    }

    pub async fn check(
        &self,
        endpoint: &Endpoint,
        client: &reqwest::Client,
        store: &dyn AcceptedStore,
    ) -> Option<Notice> {
        match endpoint.fetch(client, store).await {
            Ok(verified) => {
                let notice = self.manifest_checked(None);
                self.checked(Offer::from_manifest(&verified, CURRENT_VERSION));
                notice
            }
            Err(refusal) => {
                tracing::info!("updates: no manifest accepted: {}", refusal.code());
                let notice = self.manifest_checked(Some(&refusal));
                self.change(|p| p.last_check = Some(now_unix()));
                notice
            }
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub async fn install(
        &self,
        version: &str,
        endpoint: &Endpoint,
        client: &reqwest::Client,
        report: &(dyn Fn(Progress) + Send + Sync),
    ) -> Result<platform::Staged, UpdateError> {
        let offer = self.begin_install(version)?;
        let result = prepare(offer, endpoint, client, report).await;
        if let Err(err) = &result {
            tracing::warn!("updates: installing {version} stopped: {}", err.detail);
            self.install_failed(err);
        }
        result
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn complete(&self, staged: platform::Staged) -> Result<(), UpdateError> {
        let result = finish(staged);
        if let Err(err) = &result {
            tracing::warn!("updates: the swap did not happen: {}", err.detail);
            self.install_failed(err);
        }
        result
    }

    pub fn status(&self) -> Status {
        let persisted = self.persisted();
        let offered = self.offered();
        let check_stalled = persisted.stalled();
        Status {
            check_stalled,
            current_version: CURRENT_VERSION.to_owned(),
            snoozed: offered
                .as_ref()
                .is_some_and(|u| persisted.hides(&u.version, now_unix())),
            available: offered,
            last_check: persisted.last_check,
            last_failure: persisted.last_failure,
            installing: self.installing(),
            blocked: blocked(),
            releases_url: RELEASES_URL.to_owned(),
            manifest_refused: persisted.manifest_refused,
        }
    }
}

pub struct Updater {
    updates: Updates,
    endpoint: Endpoint,
    client: Option<reqwest::Client>,
}

impl Updater {
    pub fn new(dir: &Path) -> Self {
        let endpoint = Endpoint::current();
        let client = endpoint
            .client()
            .inspect_err(|err| tracing::warn!("updates: no client: {}", err.code()))
            .ok();
        Self {
            updates: Updates::new(dir),
            endpoint,
            client,
        }
    }

    pub fn updates(&self) -> &Updates {
        &self.updates
    }

    pub async fn check(&self) -> Option<Notice> {
        let client = self.client.as_ref()?;
        self.updates
            .check(&self.endpoint, client, &manifest::Keychain)
            .await
    }

    #[cfg(any(target_os = "macos", windows))]
    pub async fn install(
        &self,
        version: &str,
        report: &(dyn Fn(Progress) + Send + Sync),
    ) -> Result<platform::Staged, UpdateError> {
        let client = self
            .client
            .as_ref()
            .ok_or_else(|| UpdateError::new("download", "no client"))?;
        self.updates
            .install(version, &self.endpoint, client, report)
            .await
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn complete(&self, staged: platform::Staged) -> Result<(), UpdateError> {
        self.updates.complete(staged)
    }
}

pub fn await_previous(args: impl IntoIterator<Item = String>) {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg != AFTER_UPDATE_ARG {
            continue;
        }
        if let Some(pid) = args.next().and_then(|p| p.parse::<u32>().ok()) {
            wait_for_exit(pid);
        }
        return;
    }
}

#[cfg(target_os = "macos")]
fn wait_for_exit(pid: u32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    for _ in 0..100 {
        if unsafe { libc::kill(pid, 0) } != 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[cfg(not(target_os = "macos"))]
fn wait_for_exit(_pid: u32) {}

#[cfg(any(target_os = "macos", windows))]
async fn prepare(
    offer: Offer,
    endpoint: &Endpoint,
    client: &reqwest::Client,
    report: &(dyn Fn(Progress) + Send + Sync),
) -> Result<platform::Staged, UpdateError> {
    report(Progress::Starting);
    platform::preflight()?;
    let installed =
        platform::installed().ok_or_else(|| UpdateError::new("unbundled", "not installed"))?;
    if let Some(problem) = platform::location_problem(&installed) {
        return Err(UpdateError::new(problem, installed.display()));
    }
    let bytes = endpoint
        .download(client, &offer.platform, &mut throttled(report))
        .await
        .map_err(|refusal| match refusal {
            Refusal::Integrity(code) => UpdateError::new("verify", code),
            other => UpdateError::new("download", other.code()),
        })?;
    let sha256 = offer.platform.sha256.clone();
    let version = offer.available.version.clone();
    tokio::task::spawn_blocking(move || platform::stage(&bytes, &sha256, &version, CURRENT_VERSION))
        .await
        .map_err(|e| UpdateError::new("install", e))?
}

#[cfg(target_os = "macos")]
fn finish(staged: platform::Staged) -> Result<(), UpdateError> {
    let bundle =
        platform::installed().ok_or_else(|| UpdateError::new("unbundled", "not installed"))?;
    platform::finish(staged, &bundle)?;
    if let Err(err) = platform::relaunch(&bundle, std::process::id()) {
        tracing::warn!("updates: the new version did not start: {err}");
    }
    Ok(())
}

#[cfg(windows)]
fn finish(staged: platform::Staged) -> Result<(), UpdateError> {
    platform::finish(staged)
}

#[cfg(any(target_os = "macos", windows))]
pub fn sweep() {
    stage::sweep(&stage::root());
    if let Some(installed) = platform::installed() {
        platform::sweep(&installed);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn sweep() {}

#[cfg(any(target_os = "macos", windows))]
fn blocked() -> Option<&'static str> {
    match platform::installed() {
        Some(installed) => platform::location_problem(&installed),
        None => Some("unbundled"),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn blocked() -> Option<&'static str> {
    Some("unbundled")
}

#[cfg(any(target_os = "macos", windows))]
pub fn installed() -> Option<PathBuf> {
    platform::installed()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn installed() -> Option<PathBuf> {
    None
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

fn check_version(version: Option<&str>, expected: &str, current: &str) -> Result<(), UpdateError> {
    let Some(version) = version else {
        return Err(UpdateError::new("verify", "the bundle has no version"));
    };
    if version != expected {
        return Err(UpdateError::new(
            "verify",
            format!("the bundle is {version}, the release claims {expected}"),
        ));
    }
    let parse = |v: &str| semver::Version::parse(v).map_err(|e| UpdateError::new("verify", e));
    if parse(version)? <= parse(current)? {
        return Err(UpdateError::new(
            "verify",
            format!("{version} is not newer than {current}"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_reports_each_whole_percent_once() {
        let seen = std::sync::Mutex::new(Vec::new());
        let report = |p: Progress| seen.lock().unwrap().push(p);
        let mut sink = throttled(&report);
        sink(Progress::Starting);
        for received in [0, 1, 5, 10, 11, 999, 1000] {
            sink(Progress::Downloading {
                received,
                total: 1000,
            });
        }
        sink(Progress::Verifying);
        let percents: Vec<_> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|p| (*p, p.percent()))
            .map(|(p, pct)| match p {
                Progress::Downloading { .. } => pct.map(|v| v as i64).unwrap_or(-1),
                Progress::Starting => -10,
                Progress::Verifying => -20,
            })
            .collect();
        assert_eq!(percents, [-10, 0, 1, 99, 100, -20]);
    }

    #[test]
    fn progress_without_a_size_has_no_percent() {
        assert_eq!(
            Progress::Downloading {
                received: 5,
                total: 0
            }
            .percent(),
            None
        );
        assert_eq!(Progress::Verifying.percent(), None);
    }

    #[test]
    fn a_snooze_hides_only_that_version_and_only_until_it_expires() {
        let mut p = Persisted::default();
        let now = 1_000_000;
        p.snooze("0.13.0", now);
        assert!(p.hides("0.13.0", now));
        assert!(p.hides("0.13.0", now + SNOOZE_SECS - 1));
        assert!(
            !p.hides("0.13.0", now + SNOOZE_SECS),
            "the snooze must lapse"
        );
        assert!(
            !p.hides("0.13.1", now),
            "a newer release must surface through an older snooze"
        );
    }

    #[test]
    fn checks_are_due_every_six_hours_and_after_the_clock_moves_backwards() {
        let mut p = Persisted::default();
        assert!(p.due(0), "a first launch checks");
        p.last_check = Some(10_000);
        assert!(!p.due(10_000 + CHECK_EVERY_SECS - 1));
        assert!(p.due(10_000 + CHECK_EVERY_SECS));
        assert!(p.due(9_000));
    }

    #[test]
    fn state_survives_a_reload_and_a_corrupt_file_resets_to_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let updates = Updates::new(dir.path());
        updates.change(|p| {
            p.snooze("0.13.0", 42);
            p.last_check = Some(7);
        });
        assert!(!dir.path().join("updates.json.tmp").exists());
        let reloaded = Updates::new(dir.path()).persisted();
        assert_eq!(reloaded.snoozed_version.as_deref(), Some("0.13.0"));
        assert_eq!(reloaded.last_check, Some(7));

        std::fs::write(dir.path().join(STATE_FILE), b"{not json").expect("corrupt");
        assert_eq!(Updates::new(dir.path()).persisted(), Persisted::default());
    }

    #[test]
    fn a_state_file_written_by_the_tauri_app_reads_back_unchanged() {
        let dir = tempfile::tempdir().expect("tempdir");
        let written = r#"{"snoozedVersion":"0.24.1","snoozedUntil":1795000000,"lastCheck":1794990000,"lastFailure":"download"}"#;
        std::fs::write(dir.path().join(STATE_FILE), written).expect("write");
        let persisted = Updates::new(dir.path()).persisted();
        assert_eq!(persisted.snoozed_version.as_deref(), Some("0.24.1"));
        assert_eq!(persisted.snoozed_until, Some(1_795_000_000));
        assert_eq!(persisted.last_check, Some(1_794_990_000));
        assert_eq!(persisted.last_failure.as_deref(), Some("download"));
        assert_eq!(
            serde_json::to_string(&persisted).expect("encode"),
            written,
            "the file must round-trip in the 0.24.x layout"
        );
    }

    fn reached(code: &'static str) -> manifest::Refusal {
        manifest::Refusal::Integrity(code)
    }

    #[test]
    fn a_refused_manifest_is_reported_once_per_reason() {
        let mut p = Persisted::default();
        assert_eq!(
            p.manifest_checked(Some(&reached("signature")), 100),
            Some(Notice::Refused("signature"))
        );
        assert_eq!(p.manifest_checked(Some(&reached("signature")), 200), None);
        assert_eq!(
            p.manifest_checked(Some(&reached("unsigned")), 300),
            Some(Notice::Refused("unsigned"))
        );
        assert_eq!(p.manifest_checked(None, 400), None);
        assert_eq!(p.manifest_refused, None);
        assert_eq!(
            p.manifest_checked(Some(&reached("unsigned")), 500),
            Some(Notice::Refused("unsigned")),
            "a valid manifest in between resets the report"
        );
    }

    #[test]
    fn checks_stall_after_fourteen_days_of_reaching_the_host_without_a_valid_manifest() {
        let mut p = Persisted::default();
        let day = 24 * 60 * 60;
        p.manifest_checked(None, 0);
        p.manifest_checked(Some(&manifest::Refusal::Status(503)), 13 * day);
        assert!(!p.stalled());
        p.manifest_checked(Some(&manifest::Refusal::Status(503)), 14 * day);
        assert!(p.stalled());
        p.manifest_checked(None, 15 * day);
        assert!(!p.stalled(), "a valid manifest clears the stall");
    }

    #[test]
    fn time_offline_never_counts_toward_a_stall() {
        let mut p = Persisted::default();
        let day = 24 * 60 * 60;
        p.manifest_checked(None, 0);
        for d in 1..40 {
            assert_eq!(
                p.manifest_checked(Some(&manifest::Refusal::Network("offline".into())), d * day),
                None
            );
            p.manifest_checked(Some(&manifest::Refusal::Local("locked".into())), d * day);
        }
        assert!(!p.stalled());
    }

    #[test]
    fn a_first_install_that_never_sees_a_valid_manifest_still_stalls() {
        let mut p = Persisted::default();
        let day = 24 * 60 * 60;
        p.manifest_checked(Some(&reached("signature")), day);
        assert!(!p.stalled());
        p.manifest_checked(Some(&reached("signature")), 15 * day);
        assert!(p.stalled());
    }

    #[test]
    fn the_stall_notice_is_announced_once_until_it_clears() {
        let dir = tempfile::tempdir().expect("tempdir");
        let updates = Updates::new(dir.path());
        updates.change(|p| {
            p.manifest_clock = Some(0);
            p.manifest_contact = Some(0);
        });
        let failed = manifest::Refusal::Status(500);
        assert_eq!(
            updates.manifest_checked(Some(&failed)),
            Some(Notice::Stalled)
        );
        assert_eq!(updates.manifest_checked(Some(&failed)), None);
        assert!(updates.status().check_stalled);
        assert_eq!(updates.manifest_checked(None), None);
        assert!(!updates.status().check_stalled);
    }

    #[test]
    fn notes_from_a_manifest_stay_plain_text_and_bounded() {
        let body = serde_json::json!({
            "version": "0.25.0",
            "notes": format!("<script>x</script>{}", "a".repeat(NOTES_LIMIT * 2)),
            "pub_date": "2026-12-01T10:00:00Z",
            "channel": "stable",
            "platforms": {"darwin-aarch64": {"url": "https://github.com/x", "signature": "c2ln", "sha256": "a".repeat(64), "size": 1}}
        });
        let verified =
            thelemail_release::manifest::parse(&serde_json::to_vec(&body).expect("json"))
                .expect("parses");
        let offer = Available::from_manifest(&verified);
        let notes = offer.notes.expect("notes");
        assert!(notes.starts_with("<script>x</script>"));
        assert_eq!(notes.chars().count(), NOTES_LIMIT);
        assert_eq!(offer.release_url, release_url("0.25.0"));
    }

    fn offer(version: &str) -> Offer {
        Offer {
            available: Available {
                version: version.to_owned(),
                notes: None,
                published_at: None,
                release_url: release_url(version),
            },
            platform: Platform {
                url: "https://github.com/x".to_owned(),
                signature: "c2ln".to_owned(),
                sha256: "a".repeat(64),
                size: 1,
            },
        }
    }

    fn verified(version: &str) -> Verified {
        let platforms: serde_json::Map<String, serde_json::Value> =
            ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"]
                .into_iter()
                .map(|key| {
                    (
                        key.to_owned(),
                        serde_json::json!({"url": "https://github.com/x", "signature": "c2ln", "sha256": "a".repeat(64), "size": 1}),
                    )
                })
                .collect();
        let body = serde_json::json!({
            "version": version,
            "pub_date": "2026-12-01T10:00:00Z",
            "channel": "stable",
            "platforms": platforms,
        });
        thelemail_release::manifest::parse(&serde_json::to_vec(&body).expect("json"))
            .expect("parses")
    }

    const TAURI_MANIFEST: &str = include_str!("../../../fixtures/updates/latest-0.24.0.json");

    #[test]
    fn the_last_tauri_manifest_parses_once_it_carries_the_signed_fields() {
        assert_eq!(
            thelemail_release::manifest::parse(TAURI_MANIFEST.as_bytes())
                .unwrap_err()
                .code(),
            "malformed",
            "a manifest without channel, hash and size is never trusted"
        );

        let mut body: serde_json::Value = serde_json::from_str(TAURI_MANIFEST).expect("json");
        body["channel"] = "stable".into();
        let mac = (
            "6bcba0665b451ab797a041aed770e3f6f78371229d7666462e8cdf30a14e08a6",
            35_473_850u64,
        );
        let windows = (
            "74576de453a98d046f6b03cd4128adc37b5f655841ce94a9c42f041b1417a601",
            15_728_011u64,
        );
        for (key, (sha256, size)) in [
            ("darwin-aarch64", mac),
            ("darwin-x86_64", mac),
            ("windows-x86_64", windows),
        ] {
            body["platforms"][key]["sha256"] = sha256.into();
            body["platforms"][key]["size"] = size.into();
        }
        let verified =
            thelemail_release::manifest::parse(&serde_json::to_vec(&body).expect("json"))
                .expect("parses");
        assert_eq!(verified.manifest.version, "0.24.0");
        assert_eq!(verified.manifest.pub_date, "2026-11-25T15:06:51Z");

        for platform in verified.manifest.platforms.values() {
            let err =
                thelemail_release::verify(thelemail_release::PUBKEY, b"x", &platform.signature)
                    .unwrap_err();
            assert!(
                err.contains("does not match"),
                "the shipped signature must decode under the pinned key: {err}"
            );
        }

        assert!(Offer::from_manifest(&verified, "0.24.0").is_none());
        if let Some(key) = manifest::platform_key() {
            let offer = Offer::from_manifest(&verified, "0.23.0").expect("offer");
            assert_eq!(offer.platform, verified.manifest.platforms[key]);
            assert_eq!(offer.available.notes.as_deref(), Some("Thelemail 0.24.0"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_relaunched_app_waits_for_the_previous_process_to_exit() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("0.5")
            .spawn()
            .expect("spawn");
        let pid = child.id();
        let reaper = std::thread::spawn(move || child.wait());
        let started = std::time::Instant::now();
        await_previous([
            "thelemail".to_owned(),
            AFTER_UPDATE_ARG.to_owned(),
            pid.to_string(),
        ]);
        assert!(started.elapsed() >= std::time::Duration::from_millis(400));
        reaper.join().expect("join").expect("wait");

        let started = std::time::Instant::now();
        await_previous(["thelemail".to_owned()]);
        await_previous([AFTER_UPDATE_ARG.to_owned(), "nope".to_owned()]);
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn a_signed_manifest_offers_only_a_newer_version_for_this_platform() {
        assert!(Offer::from_manifest(&verified("0.25.0"), "0.24.1").is_some());
        assert!(
            Offer::from_manifest(&verified("0.24.1"), "0.24.1").is_none(),
            "the running version is not offered again"
        );
        assert!(
            Offer::from_manifest(&verified("0.23.0"), "0.24.1").is_none(),
            "a signed older release is not offered"
        );
        let mut other = verified("0.25.0");
        other.manifest.platforms.clear();
        assert!(Offer::from_manifest(&other, "0.24.1").is_none());
    }

    #[test]
    fn an_offer_is_announced_once_until_snoozed_or_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let updates = Updates::new(dir.path());
        updates.checked(Some(offer("0.25.0")));
        assert_eq!(
            updates.announcement().map(|a| a.version),
            Some("0.25.0".to_owned())
        );
        assert!(updates.announcement().is_none());
        updates.snooze("0.25.0");
        assert!(updates.announcement().is_none());
        assert!(updates.status().snoozed);
        updates.checked(Some(offer("0.25.1")));
        assert_eq!(
            updates.announcement().map(|a| a.version),
            Some("0.25.1".to_owned())
        );
    }

    #[test]
    fn only_the_offered_version_installs_and_only_once_at_a_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        let updates = Updates::new(dir.path());
        updates.checked(Some(offer("0.25.0")));
        assert_eq!(updates.begin_install("0.24.9").unwrap_err().code, "stale");
        assert!(!updates.installing());
        assert!(updates.begin_install("0.25.0").is_ok());
        assert_eq!(updates.begin_install("0.25.0").unwrap_err().code, "busy");
        updates.install_failed(&UpdateError::new("download", "offline"));
        assert!(!updates.installing());
        assert_eq!(updates.status().last_failure.as_deref(), Some("download"));
    }

    #[test]
    fn an_installer_must_match_the_release_and_be_newer() {
        assert!(check_version(Some("0.13.0"), "0.13.0", "0.12.0").is_ok());
        assert!(
            check_version(Some("0.11.0"), "0.13.0", "0.12.0").is_err(),
            "an old signed build relabelled as new must be refused"
        );
        assert!(
            check_version(Some("0.12.0"), "0.12.0", "0.12.0").is_err(),
            "reinstalling the running version is not an update"
        );
        assert!(
            check_version(Some("0.11.0"), "0.11.0", "0.12.0").is_err(),
            "a downgrade must be refused even when the manifest agrees"
        );
        assert!(check_version(None, "0.13.0", "0.12.0").is_err());
        assert!(check_version(Some("not-a-version"), "not-a-version", "0.12.0").is_err());
    }
}
