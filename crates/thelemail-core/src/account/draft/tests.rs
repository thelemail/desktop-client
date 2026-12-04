use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use thelemail_i18n::{DateFormat, TimeFormat};
use tokio::sync::oneshot;

use super::{Backend, Draft, Edit, Job, Key, SaveState, Section, Server, Values};
use crate::account::settings::{MarkRead, ReplyDefault};
use crate::api::ApiError;

type Gate = oneshot::Receiver<Result<(), ApiError>>;

#[derive(Default)]
struct Fake {
    server: Arc<Mutex<Option<Server>>>,
    loads: Mutex<VecDeque<Server>>,
    load_gate: Mutex<Option<oneshot::Receiver<()>>>,
    puts: Mutex<Vec<Job>>,
    results: Mutex<VecDeque<Result<(), ApiError>>>,
    gates: Mutex<VecDeque<Gate>>,
}

impl Fake {
    fn loaded(values: Values) -> Arc<Self> {
        let fake = Arc::new(Self::default());
        fake.loads.lock().unwrap().push_back(Server::Loaded(values));
        fake
    }

    fn failing() -> Arc<Self> {
        let fake = Arc::new(Self::default());
        fake.loads.lock().unwrap().push_back(Server::Failed);
        fake
    }

    fn next_load(&self, server: Server) {
        self.loads.lock().unwrap().push_back(server);
    }

    fn set_server(&self, server: Server) {
        *self.server.lock().unwrap() = Some(server);
    }

    fn fail_next(&self) {
        self.results
            .lock()
            .unwrap()
            .push_back(Err(ApiError::Request));
    }

    fn hold_next(&self) -> oneshot::Sender<Result<(), ApiError>> {
        let (tx, rx) = oneshot::channel();
        self.gates.lock().unwrap().push_back(rx);
        tx
    }

    fn hold_load(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        *self.load_gate.lock().unwrap() = Some(rx);
        tx
    }

    fn puts(&self) -> Vec<Job> {
        std::mem::take(&mut *self.puts.lock().unwrap())
    }
}

impl Backend for Fake {
    fn server(&self, _account_id: &str) -> Server {
        self.server.lock().unwrap().unwrap_or(Server::Pending)
    }

    fn load(&self, _account_id: &str) -> BoxFuture<'static, ()> {
        let next = self.loads.lock().unwrap().pop_front();
        let gate = self.load_gate.lock().unwrap().take();
        let server = self.server.clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            if let Some(next) = next {
                *server.lock().unwrap() = Some(next);
            }
        })
    }

    fn persist(&self, _account_id: &str, job: Job) -> BoxFuture<'static, Result<(), ApiError>> {
        self.puts.lock().unwrap().push(job);
        let gate = self.gates.lock().unwrap().pop_front();
        let result = self.results.lock().unwrap().pop_front().unwrap_or(Ok(()));
        Box::pin(async move {
            match gate {
                Some(gate) => gate.await.unwrap_or(Err(ApiError::Request)),
                None => result,
            }
        })
    }
}

async fn settle() {
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
}

async fn wait(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

fn localization(date: DateFormat, time: TimeFormat) -> Values {
    let mut values = Values::default();
    values.localization.date_format = date;
    values.localization.time_format = time;
    values
}

fn edit_for(key: Key) -> Edit {
    match key {
        Key::MarkRead => Edit::MarkRead(MarkRead::Never),
        Key::StripTrack => Edit::StripTrack(false),
        Key::ShareSpamHeaders => Edit::ShareSpamHeaders(true),
        Key::DateFmt => Edit::DateFmt(DateFormat::Iso),
        Key::TimeFmt => Edit::TimeFmt(TimeFormat::H12),
        Key::ConfirmExternal => Edit::ConfirmExternal(false),
        Key::ConfirmSubject => Edit::ConfirmSubject(false),
        Key::ConfirmUnencrypted => Edit::ConfirmUnencrypted(false),
        Key::ReplyDefault => Edit::ReplyDefault(ReplyDefault::All),
    }
}

fn section_of(job: &Job) -> Section {
    match job {
        Job::OpenMessage(_) => Section::OpenMessage,
        Job::Privacy(_) => Section::Privacy,
        Job::Localization(_) => Section::Localization,
        Job::Composing(_) => Section::Composing,
    }
}

#[tokio::test(start_paused = true)]
async fn saves_every_key_to_its_section() {
    for key in Key::ALL {
        let fake = Fake::loaded(Values::default());
        let draft = Draft::new("acc", fake.clone());
        draft.hydrate().await;
        draft.set(edit_for(key));
        wait(1000).await;
        let sections: Vec<Section> = fake.puts().iter().map(section_of).collect();
        assert_eq!(sections, vec![key.section()], "{key:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn waits_for_the_debounce_before_saving() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    draft.set(Edit::DateFmt(DateFormat::Iso));
    assert_eq!(draft.state(), SaveState::Saving);
    wait(500).await;
    draft.set(Edit::TimeFmt(TimeFormat::H12));
    wait(500).await;
    assert!(fake.puts().is_empty());
    wait(200).await;
    assert_eq!(
        fake.puts(),
        vec![Job::Localization(
            localization(DateFormat::Iso, TimeFormat::H12).localization
        )]
    );
}

#[tokio::test(start_paused = true)]
async fn shows_saved_then_idle() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    draft.set(Edit::StripTrack(false));
    wait(700).await;
    assert_eq!(draft.state(), SaveState::Saved);
    wait(2000).await;
    assert_eq!(draft.state(), SaveState::Saved);
    wait(300).await;
    assert_eq!(draft.state(), SaveState::Idle);
}

#[tokio::test(start_paused = true)]
async fn sends_no_defaults_for_siblings_when_edited_before_load() {
    let fake = Fake::loaded(localization(DateFormat::Dmy, TimeFormat::H12));
    let release = fake.hold_load();
    let draft = Draft::new("acc", fake.clone());
    let hydrating = tokio::spawn({
        let draft = draft.clone();
        async move { draft.hydrate().await }
    });
    draft.set(Edit::DateFmt(DateFormat::Iso));
    wait(1000).await;
    assert!(fake.puts().is_empty());
    release.send(()).unwrap();
    hydrating.await.unwrap();
    settle().await;
    assert_eq!(
        fake.puts(),
        vec![Job::Localization(
            localization(DateFormat::Iso, TimeFormat::H12).localization
        )]
    );
    let values = draft.values();
    assert_eq!(values.localization.date_format, DateFormat::Iso);
    assert_eq!(values.localization.time_format, TimeFormat::H12);
}

#[tokio::test(start_paused = true)]
async fn keeps_an_edit_made_while_loading() {
    let mut server = Values::default();
    server.composing.confirm_external = false;
    let fake = Fake::loaded(server);
    let release = fake.hold_load();
    let draft = Draft::new("acc", fake.clone());
    let hydrating = tokio::spawn({
        let draft = draft.clone();
        async move { draft.hydrate().await }
    });
    draft.set(Edit::ReplyDefault(ReplyDefault::All));
    release.send(()).unwrap();
    hydrating.await.unwrap();
    let values = draft.values();
    assert_eq!(values.composing.reply_default, ReplyDefault::All);
    assert!(!values.composing.confirm_external);
    wait(1000).await;
    let mut expected = server.composing;
    expected.reply_default = ReplyDefault::All;
    assert_eq!(fake.puts(), vec![Job::Composing(expected)]);
}

#[tokio::test(start_paused = true)]
async fn does_not_save_when_the_load_failed() {
    let fake = Fake::failing();
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    draft.set(Edit::ConfirmSubject(false));
    wait(5000).await;
    assert!(fake.puts().is_empty());
    draft.flush_pending();
    settle().await;
    assert!(fake.puts().is_empty());
    assert_eq!(draft.state(), SaveState::Error);
}

#[tokio::test(start_paused = true)]
async fn retry_reloads_then_saves_over_the_stored_section() {
    let fake = Fake::failing();
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    draft.set(Edit::MarkRead(MarkRead::Immediately));
    wait(1000).await;
    assert!(fake.puts().is_empty());
    let mut server = Values::default();
    server.open_message.mark_read = MarkRead::After2s;
    fake.next_load(Server::Loaded(server));
    draft.retry();
    assert_eq!(draft.state(), SaveState::Saving);
    settle().await;
    assert_eq!(
        fake.puts(),
        vec![Job::OpenMessage(crate::account::settings::OpenMessage {
            mark_read: MarkRead::Immediately
        })]
    );
}

#[tokio::test(start_paused = true)]
async fn hydrate_after_failed_load_shows_error_for_pending_edits() {
    let fake = Fake::failing();
    let draft = Draft::new("acc", fake.clone());
    draft.set(Edit::StripTrack(false));
    draft.hydrate().await;
    assert_eq!(draft.state(), SaveState::Error);
}

#[tokio::test(start_paused = true)]
async fn keeps_an_in_flight_edit_when_settings_refresh() {
    let fake = Fake::loaded(localization(DateFormat::Dmy, TimeFormat::H24));
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    let put = fake.hold_next();
    draft.set(Edit::TimeFmt(TimeFormat::H12));
    wait(700).await;
    fake.set_server(Server::Loaded(localization(
        DateFormat::Mdy,
        TimeFormat::H24,
    )));
    draft.sync();
    let values = draft.values();
    assert_eq!(values.localization.time_format, TimeFormat::H12);
    assert_eq!(values.localization.date_format, DateFormat::Mdy);
    put.send(Ok(())).unwrap();
    settle().await;
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn a_failed_save_keeps_the_edit_and_retries_with_backoff() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    fake.fail_next();
    fake.fail_next();
    draft.set(Edit::StripTrack(false));
    wait(700).await;
    assert_eq!(fake.puts().len(), 1);
    let snapshot = draft.snapshot();
    assert_eq!(snapshot.state, SaveState::Error);
    assert_eq!(snapshot.failures, 1);
    assert!(!snapshot.values.privacy.strip_tracking_params);
    wait(1800).await;
    assert!(fake.puts().is_empty());
    wait(200).await;
    assert_eq!(fake.puts().len(), 1);
    assert_eq!(draft.snapshot().failures, 1);
    wait(3800).await;
    assert!(fake.puts().is_empty());
    wait(200).await;
    assert_eq!(fake.puts().len(), 1);
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn retry_resets_the_backoff_and_saves_now() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    fake.fail_next();
    draft.set(Edit::ShareSpamHeaders(true));
    wait(700).await;
    fake.puts();
    draft.retry();
    settle().await;
    let mut expected = Values::default().privacy;
    expected.share_spam_headers = Some(true);
    assert_eq!(fake.puts(), vec![Job::Privacy(expected)]);
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn an_edit_during_a_save_is_saved_next() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    let put = fake.hold_next();
    draft.set(Edit::ConfirmExternal(false));
    wait(700).await;
    draft.set(Edit::ConfirmSubject(false));
    draft.flush_pending();
    settle().await;
    put.send(Ok(())).unwrap();
    wait(1000).await;
    let puts = fake.puts();
    assert_eq!(puts.len(), 2);
    let Job::Composing(last) = puts[1] else {
        panic!("expected composing");
    };
    assert!(!last.confirm_subject);
    assert_eq!(draft.state(), SaveState::Saved);
}

#[tokio::test(start_paused = true)]
async fn a_closed_draft_stops_saving() {
    let fake = Fake::loaded(Values::default());
    let draft = Draft::new("acc", fake.clone());
    draft.hydrate().await;
    draft.set(Edit::StripTrack(false));
    draft.close();
    wait(1000).await;
    assert!(fake.puts().is_empty());
}

#[test]
fn a_job_keeps_unedited_server_keys() {
    let mut server = Values::default();
    server.privacy.share_spam_headers = None;
    let mut draft = server;
    draft.privacy.strip_tracking_params = false;
    draft.privacy.share_spam_headers = Some(true);
    let edited = [Key::StripTrack].into_iter().collect();
    let job = super::job(Section::Privacy, &server, &draft, &edited);
    let mut expected = server.privacy;
    expected.strip_tracking_params = false;
    assert_eq!(job, Job::Privacy(expected));
}
