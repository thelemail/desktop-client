use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::{BoxFuture, join_all};
use thelemail_i18n::{DateFormat, TimeFormat};
use tokio::sync::watch;

use super::AccountSettings;
use super::settings::{Composing, Localization, MarkRead, OpenMessage, Privacy, ReplyDefault};
use crate::Core;
use crate::api::ApiError;

pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(600);
pub const SAVED_SETTLE_DELAY: Duration = Duration::from_millis(2200);
pub const RETRY_BASE_DELAY: Duration = Duration::from_secs(2);
pub const RETRY_MAX_DELAY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    MarkRead,
    StripTrack,
    ShareSpamHeaders,
    DateFmt,
    TimeFmt,
    ConfirmExternal,
    ConfirmSubject,
    ConfirmUnencrypted,
    ReplyDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    OpenMessage,
    Privacy,
    Localization,
    Composing,
}

impl Section {
    const ALL: [Self; 4] = [
        Self::OpenMessage,
        Self::Privacy,
        Self::Localization,
        Self::Composing,
    ];
}

impl Key {
    pub const ALL: [Self; 9] = [
        Self::MarkRead,
        Self::StripTrack,
        Self::ShareSpamHeaders,
        Self::DateFmt,
        Self::TimeFmt,
        Self::ConfirmExternal,
        Self::ConfirmSubject,
        Self::ConfirmUnencrypted,
        Self::ReplyDefault,
    ];

    pub fn section(self) -> Section {
        match self {
            Self::MarkRead => Section::OpenMessage,
            Self::StripTrack | Self::ShareSpamHeaders => Section::Privacy,
            Self::DateFmt | Self::TimeFmt => Section::Localization,
            Self::ConfirmExternal
            | Self::ConfirmSubject
            | Self::ConfirmUnencrypted
            | Self::ReplyDefault => Section::Composing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    MarkRead(MarkRead),
    StripTrack(bool),
    ShareSpamHeaders(bool),
    DateFmt(DateFormat),
    TimeFmt(TimeFormat),
    ConfirmExternal(bool),
    ConfirmSubject(bool),
    ConfirmUnencrypted(bool),
    ReplyDefault(ReplyDefault),
}

impl Edit {
    pub fn key(self) -> Key {
        match self {
            Self::MarkRead(_) => Key::MarkRead,
            Self::StripTrack(_) => Key::StripTrack,
            Self::ShareSpamHeaders(_) => Key::ShareSpamHeaders,
            Self::DateFmt(_) => Key::DateFmt,
            Self::TimeFmt(_) => Key::TimeFmt,
            Self::ConfirmExternal(_) => Key::ConfirmExternal,
            Self::ConfirmSubject(_) => Key::ConfirmSubject,
            Self::ConfirmUnencrypted(_) => Key::ConfirmUnencrypted,
            Self::ReplyDefault(_) => Key::ReplyDefault,
        }
    }

    fn apply(self, values: &mut Values) {
        match self {
            Self::MarkRead(v) => values.open_message.mark_read = v,
            Self::StripTrack(v) => values.privacy.strip_tracking_params = v,
            Self::ShareSpamHeaders(v) => values.privacy.share_spam_headers = Some(v),
            Self::DateFmt(v) => values.localization.date_format = v,
            Self::TimeFmt(v) => values.localization.time_format = v,
            Self::ConfirmExternal(v) => values.composing.confirm_external = v,
            Self::ConfirmSubject(v) => values.composing.confirm_subject = v,
            Self::ConfirmUnencrypted(v) => values.composing.confirm_unencrypted = v,
            Self::ReplyDefault(v) => values.composing.reply_default = v,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Values {
    pub open_message: OpenMessage,
    pub privacy: Privacy,
    pub localization: Localization,
    pub composing: Composing,
}

impl Values {
    pub fn of(settings: &AccountSettings) -> Self {
        Self {
            open_message: settings.open_message,
            privacy: settings.privacy,
            localization: settings.localization,
            composing: settings.composing,
        }
    }

    pub fn share_spam_headers(&self) -> bool {
        self.privacy.share_spam_headers == Some(true)
    }

    fn copy(&mut self, key: Key, from: &Values) {
        match key {
            Key::MarkRead => self.open_message.mark_read = from.open_message.mark_read,
            Key::StripTrack => {
                self.privacy.strip_tracking_params = from.privacy.strip_tracking_params;
            }
            Key::ShareSpamHeaders => {
                self.privacy.share_spam_headers = Some(from.share_spam_headers());
            }
            Key::DateFmt => self.localization.date_format = from.localization.date_format,
            Key::TimeFmt => self.localization.time_format = from.localization.time_format,
            Key::ConfirmExternal => {
                self.composing.confirm_external = from.composing.confirm_external;
            }
            Key::ConfirmSubject => self.composing.confirm_subject = from.composing.confirm_subject,
            Key::ConfirmUnencrypted => {
                self.composing.confirm_unencrypted = from.composing.confirm_unencrypted;
            }
            Key::ReplyDefault => self.composing.reply_default = from.composing.reply_default,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    OpenMessage(OpenMessage),
    Privacy(Privacy),
    Localization(Localization),
    Composing(Composing),
}

pub fn job(section: Section, server: &Values, draft: &Values, edited: &HashSet<Key>) -> Job {
    let mut next = *server;
    for key in edited.iter().copied().filter(|k| k.section() == section) {
        next.copy(key, draft);
    }
    match section {
        Section::OpenMessage => Job::OpenMessage(next.open_message),
        Section::Privacy => Job::Privacy(next.privacy),
        Section::Localization => Job::Localization(next.localization),
        Section::Composing => Job::Composing(next.composing),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Server {
    Pending,
    Loaded(Values),
    Failed,
}

pub trait Participant: Send + Sync + 'static {
    fn dirty(&self) -> bool;
    fn save(&self) -> BoxFuture<'static, Result<(), ApiError>>;
}

pub trait Backend: Send + Sync + 'static {
    fn server(&self, account_id: &str) -> Server;
    fn load(&self, account_id: &str) -> BoxFuture<'static, ()>;
    fn persist(&self, account_id: &str, job: Job) -> BoxFuture<'static, Result<(), ApiError>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SaveState {
    #[default]
    Idle,
    Saving,
    Saved,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub values: Values,
    pub state: SaveState,
    pub failures: u64,
}

#[derive(Default)]
struct Inner {
    values: Values,
    edited: HashSet<Key>,
    in_flight: HashSet<Key>,
    state: SaveState,
    synced: bool,
    retry_delay: Duration,
    failing: bool,
    failures: u64,
    flushing: bool,
    flush_again: bool,
    save_timer: u64,
    settle_timer: u64,
    retry_timer: u64,
    closed: bool,
}

impl Inner {
    fn unsaved(&self, key: Key) -> bool {
        self.edited.contains(&key) || self.in_flight.contains(&key)
    }
}

pub struct Draft {
    account_id: String,
    backend: Arc<dyn Backend>,
    inner: Mutex<Inner>,
    participants: Mutex<Vec<Arc<dyn Participant>>>,
    version: watch::Sender<u64>,
}

impl Draft {
    pub fn new(account_id: impl Into<String>, backend: Arc<dyn Backend>) -> Arc<Self> {
        let (version, _) = watch::channel(0);
        let draft = Arc::new(Self {
            account_id: account_id.into(),
            backend,
            inner: Mutex::new(Inner {
                retry_delay: RETRY_BASE_DELAY,
                ..Inner::default()
            }),
            participants: Mutex::default(),
            version,
        });
        draft.sync();
        draft
    }

    pub fn for_core(core: &Arc<Core>, account_id: impl Into<String>) -> Arc<Self> {
        Self::new(account_id, Arc::new(CoreBackend(core.clone())))
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    pub fn snapshot(&self) -> Snapshot {
        let inner = self.lock();
        Snapshot {
            values: inner.values,
            state: inner.state,
            failures: inner.failures,
        }
    }

    pub fn values(&self) -> Values {
        self.lock().values
    }

    pub fn state(&self) -> SaveState {
        self.lock().state
    }

    pub fn server(&self) -> Server {
        if self.lock().synced {
            return Server::Loaded(self.values());
        }
        match self.backend.server(&self.account_id) {
            Server::Loaded(_) => Server::Pending,
            other => other,
        }
    }

    pub fn close(&self) {
        let mut inner = self.lock();
        inner.closed = true;
        inner.save_timer += 1;
        inner.settle_timer += 1;
        inner.retry_timer += 1;
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("settings draft")
    }

    pub fn attach(&self, participant: Arc<dyn Participant>) {
        self.participants
            .lock()
            .expect("draft participants")
            .push(participant);
    }

    fn dirty_participants(&self) -> Vec<Arc<dyn Participant>> {
        self.participants
            .lock()
            .expect("draft participants")
            .iter()
            .filter(|p| p.dirty())
            .cloned()
            .collect()
    }

    fn has_pending(&self, inner: &Inner) -> bool {
        !inner.edited.is_empty() || !self.dirty_participants().is_empty()
    }

    fn changed(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    pub async fn hydrate(self: &Arc<Self>) {
        self.backend.load(&self.account_id).await;
        self.sync();
        let failed = matches!(self.backend.server(&self.account_id), Server::Failed);
        let mut inner = self.lock();
        if failed && !inner.edited.is_empty() && !inner.closed {
            inner.state = SaveState::Error;
            drop(inner);
            self.changed();
        }
    }

    pub fn sync(self: &Arc<Self>) {
        let Server::Loaded(server) = self.backend.server(&self.account_id) else {
            return;
        };
        let flush = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            for key in Key::ALL {
                if !inner.unsaved(key) {
                    inner.values.copy(key, &server);
                }
            }
            let first = !inner.synced;
            inner.synced = true;
            let flush = first && !inner.edited.is_empty() && !inner.flushing && !inner.failing;
            if flush {
                inner.save_timer += 1;
            }
            flush
        };
        self.changed();
        if flush {
            self.spawn_flush();
        }
    }

    pub fn set(self: &Arc<Self>, edit: Edit) {
        {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            edit.apply(&mut inner.values);
            inner.edited.insert(edit.key());
        }
        self.schedule_autosave();
    }

    pub fn schedule_autosave(self: &Arc<Self>) {
        let generation = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            inner.state = SaveState::Saving;
            inner.settle_timer += 1;
            inner.retry_timer += 1;
            inner.save_timer += 1;
            inner.save_timer
        };
        self.changed();
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(AUTOSAVE_DELAY).await;
            if this.lock().save_timer == generation {
                this.flush().await;
            }
        });
    }

    pub fn flush_pending(self: &Arc<Self>) {
        {
            let mut inner = self.lock();
            if inner.closed || !self.has_pending(&inner) {
                return;
            }
            inner.save_timer += 1;
        }
        self.spawn_flush();
    }

    pub fn retry(self: &Arc<Self>) {
        let failed = matches!(self.backend.server(&self.account_id), Server::Failed);
        {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            inner.retry_timer += 1;
            inner.retry_delay = RETRY_BASE_DELAY;
            if failed {
                inner.state = SaveState::Saving;
            }
        }
        if failed {
            self.changed();
            let this = self.clone();
            tokio::spawn(async move { this.hydrate().await });
            return;
        }
        self.flush_pending();
    }

    fn spawn_flush(self: &Arc<Self>) {
        let this = self.clone();
        tokio::spawn(async move { this.flush().await });
    }

    pub async fn flush(self: &Arc<Self>) {
        let server = self.backend.server(&self.account_id);
        let participants = self.dirty_participants();
        let jobs = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            if inner.flushing {
                inner.flush_again = true;
                return;
            }
            let jobs = match server {
                Server::Loaded(server) => take_jobs(&mut inner, &server),
                _ => Vec::new(),
            };
            if jobs.is_empty() && participants.is_empty() {
                if !inner.edited.is_empty() {
                    if server == Server::Failed {
                        inner.state = SaveState::Error;
                    }
                } else if inner.state == SaveState::Saving {
                    inner.state = SaveState::Idle;
                }
                drop(inner);
                self.changed();
                return;
            }
            inner.flushing = true;
            inner.state = SaveState::Saving;
            inner.settle_timer += 1;
            jobs
        };
        self.changed();
        let (results, saved) = futures_util::join!(
            join_all(
                jobs.iter()
                    .map(|(job, _)| self.backend.persist(&self.account_id, *job)),
            ),
            join_all(participants.iter().map(|p| p.save()))
        );
        let (failed, again) = {
            let mut inner = self.lock();
            if inner.closed {
                return;
            }
            let mut failed = saved.iter().any(Result::is_err);
            for ((_, keys), result) in jobs.iter().zip(&results) {
                for key in keys {
                    inner.in_flight.remove(key);
                }
                if result.is_err() {
                    failed = true;
                    inner.edited.extend(keys.iter().copied());
                }
            }
            let again = inner.flush_again;
            inner.flushing = false;
            inner.flush_again = false;
            (failed, again)
        };
        if failed {
            self.fail();
        } else if !again {
            self.succeed();
        }
        if again && !failed {
            self.schedule_autosave();
        }
    }

    fn succeed(self: &Arc<Self>) {
        let generation = {
            let mut inner = self.lock();
            inner.retry_timer += 1;
            inner.retry_delay = RETRY_BASE_DELAY;
            inner.failing = false;
            if self.has_pending(&inner) {
                None
            } else {
                inner.state = SaveState::Saved;
                inner.settle_timer += 1;
                Some(inner.settle_timer)
            }
        };
        let Some(generation) = generation else {
            self.schedule_autosave();
            return;
        };
        self.changed();
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SAVED_SETTLE_DELAY).await;
            let settled = {
                let mut inner = this.lock();
                let settled = inner.settle_timer == generation && inner.state == SaveState::Saved;
                if settled {
                    inner.state = SaveState::Idle;
                }
                settled
            };
            if settled {
                this.changed();
            }
        });
    }

    fn fail(self: &Arc<Self>) {
        let (delay, generation) = {
            let mut inner = self.lock();
            inner.state = SaveState::Error;
            if !inner.failing {
                inner.failing = true;
                inner.failures += 1;
            }
            inner.retry_timer += 1;
            let delay = inner.retry_delay;
            inner.retry_delay = (delay * 2).min(RETRY_MAX_DELAY);
            (delay, inner.retry_timer)
        };
        self.changed();
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let due = {
                let inner = this.lock();
                inner.retry_timer == generation && !inner.closed && this.has_pending(&inner)
            };
            if due {
                this.flush().await;
            }
        });
    }
}

type Taken = (Job, Vec<Key>);

fn take_jobs(inner: &mut Inner, server: &Values) -> Vec<Taken> {
    let mut jobs = Vec::new();
    for section in Section::ALL {
        let keys: HashSet<Key> = inner
            .edited
            .iter()
            .copied()
            .filter(|k| k.section() == section)
            .collect();
        if keys.is_empty() {
            continue;
        }
        for key in &keys {
            inner.edited.remove(key);
            inner.in_flight.insert(*key);
        }
        jobs.push((
            job(section, server, &inner.values, &keys),
            keys.into_iter().collect(),
        ));
    }
    jobs
}

struct CoreBackend(Arc<Core>);

impl Backend for CoreBackend {
    fn server(&self, account_id: &str) -> Server {
        match self.0.account().settings(account_id) {
            thelemail_state::Resource::Loaded(s) | thelemail_state::Resource::Refreshing(s) => {
                Server::Loaded(Values::of(&s))
            }
            thelemail_state::Resource::Failed { data: Some(s), .. } => {
                Server::Loaded(Values::of(&s))
            }
            thelemail_state::Resource::Failed { data: None, .. } => Server::Failed,
            thelemail_state::Resource::NotLoaded | thelemail_state::Resource::Loading => {
                Server::Pending
            }
        }
    }

    fn load(&self, account_id: &str) -> BoxFuture<'static, ()> {
        let core = self.0.clone();
        let account_id = account_id.to_owned();
        Box::pin(async move { super::load_settings(&core, &account_id).await })
    }

    fn persist(&self, account_id: &str, job: Job) -> BoxFuture<'static, Result<(), ApiError>> {
        let core = self.0.clone();
        let account_id = account_id.to_owned();
        Box::pin(async move {
            match job {
                Job::OpenMessage(v) => super::persist_open_message(&core, &account_id, v).await,
                Job::Privacy(v) => super::persist_privacy(&core, &account_id, v).await,
                Job::Localization(v) => super::persist_localization(&core, &account_id, v).await,
                Job::Composing(v) => super::persist_composing(&core, &account_id, v).await,
            }
        })
    }
}

#[cfg(test)]
mod tests;
