use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, PathPromptOptions, SharedString,
    Subscription, Window,
};
use thelemail_core::account;
use thelemail_core::api::recovery_kits::Package;
use thelemail_core::recovery;
use thelemail_core::recovery::kit::{self, KitInput, KitText};
use thelemail_core::recovery::offline::{self, KitFile, OfflineError, Prepared};
use thelemail_core::recovery::phrase;
use thelemail_i18n::dates::format_date_spelled;
use thelemail_i18n::{DateFormat, DateStyle, TimeFormat, m};
use zeroize::Zeroizing;

use crate::account_head::blocked_message;
use crate::secure::{self, CaptureGuard};
use crate::services::Services;
use crate::settings::security::phrase::quiz_passed;
use crate::settings::task;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Pdf,
    Copy,
    Print,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowEvent {
    Prepared,
    Blocked,
    Submitted,
    Activated,
    Checked,
}

pub struct KitFlow {
    account_id: String,
    email: String,
    kit: Option<Arc<Prepared>>,
    stored: Option<Package>,
    active: bool,
    file: Option<KitFile>,
    quiz: Vec<usize>,
    answers: Vec<Entity<InputState>>,
    revealed: bool,
    kept: Vec<Way>,
    copy_error: Option<SharedString>,
    checked: bool,
    working: bool,
    error: Option<SharedString>,
    capture: Option<CaptureGuard>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<FlowEvent> for KitFlow {}

fn failure(err: &OfflineError, fallback: &'static str) -> SharedString {
    match err {
        OfflineError::ConfirmNeeded => m::recovery_start_confirm_needed(),
        OfflineError::Head(blocked) => blocked_message(*blocked),
        OfflineError::Locked => m::settings_ceremony_recovery_err_locked(),
        _ => fallback,
    }
    .into()
}

fn check_failure(err: &OfflineError) -> SharedString {
    match err {
        OfflineError::OtherFile => m::offline_kit_err_other().into(),
        OfflineError::OlderFile => m::offline_kit_err_older().into(),
        OfflineError::File(_) | OfflineError::Refused(_) => m::offline_kit_err_damaged().into(),
        _ => failure(err, m::offline_kit_err_check()),
    }
}

impl KitFlow {
    pub fn new(
        account_id: String,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let answers: Vec<_> = (0..phrase::QUIZ)
            .map(|_| cx.new(|cx| InputState::new(window, cx)))
            .collect();
        let subscriptions = answers
            .iter()
            .map(|state| {
                cx.subscribe(state, |_, _, event: &InputEvent, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => cx.emit(FlowEvent::Submitted),
                    _ => {}
                })
            })
            .collect();
        Self {
            account_id,
            email,
            kit: None,
            stored: None,
            active: false,
            file: None,
            quiz: Vec::new(),
            answers,
            revealed: false,
            kept: Vec::new(),
            copy_error: None,
            checked: false,
            working: false,
            error: None,
            capture: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn words(&self) -> Option<&[Zeroizing<String>]> {
        self.kit.as_ref().map(|kit| kit.words())
    }

    pub fn quiz(&self) -> &[usize] {
        &self.quiz
    }

    pub fn answers(&self) -> &[Entity<InputState>] {
        &self.answers
    }

    pub fn is_revealed(&self) -> bool {
        self.revealed
    }

    pub fn is_kept(&self, way: Way) -> bool {
        self.kept.contains(&way)
    }

    pub fn copy_error(&self) -> Option<&SharedString> {
        self.copy_error.as_ref()
    }

    pub fn has_file(&self) -> bool {
        self.file.is_some()
    }

    pub fn is_checked(&self) -> bool {
        self.checked
    }

    pub fn is_working(&self) -> bool {
        self.working
    }

    pub fn error(&self) -> Option<&SharedString> {
        self.error.as_ref()
    }

    pub fn all_correct(&self, cx: &App) -> bool {
        quiz_passed(&self.quiz, &self.answers, self.words(), cx)
    }

    pub fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    pub fn focus_quiz(&self, window: &mut Window, cx: &mut App) {
        if let Some(first) = self.answers.first() {
            first.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.working = true;
        self.error = None;
        cx.notify();
    }

    pub fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        if self.kit.is_some() {
            cx.emit(FlowEvent::Prepared);
            return;
        }
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move {
                if !offline::available(&core, &account_id).await? {
                    return Ok(None);
                }
                offline::prepare(&core, &account_id).await.map(Some)
            },
            |this, result: Result<Option<Prepared>, OfflineError>, cx| {
                this.working = false;
                match result {
                    Ok(Some(kit)) => {
                        this.quiz = phrase::quiz(phrase::WORDS);
                        this.kit = Some(Arc::new(kit));
                        cx.emit(FlowEvent::Prepared);
                    }
                    Ok(None) => cx.emit(FlowEvent::Blocked),
                    Err(err) => {
                        tracing::warn!("recovery kit: making the kit failed: {err}");
                        this.error = Some(failure(&err, m::offline_kit_create_failed()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    pub fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kit.is_some() && !self.revealed {
            self.capture = Some(CaptureGuard::new(window));
            self.revealed = true;
            cx.notify();
        }
    }

    pub fn keep(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kit) = self.kit.clone().filter(|_| self.revealed) else {
            return;
        };
        self.copy_error = None;
        match way {
            Way::Copy => {
                let copied = secure::copy_secret(&kit.phrase(), cx);
                self.kept_as(way, copied, m::recovery_start_copy_failed());
            }
            Way::Print => {
                let printed = secure::print_pdf(window, &sheet(&kit, &self.email));
                self.kept_as(way, printed, m::recovery_start_save_failed());
            }
            Way::Pdf => {
                let bytes = sheet(&kit, &self.email);
                let chosen =
                    cx.prompt_for_new_path(&secure::default_directory(), Some(kit::FILENAME));
                cx.spawn_in(window, async move |this, cx| {
                    let written = match chosen.await {
                        Ok(Ok(Some(path))) => {
                            cx.background_executor()
                                .spawn(async move { secure::write_private(&path, &bytes) })
                                .await
                        }
                        Ok(Ok(None)) => return,
                        _ => Err(std::io::Error::other("no save dialog")),
                    };
                    let _ = this.update(cx, |this, cx| {
                        if let Err(err) = &written {
                            tracing::warn!("recovery kit: saving the words failed: {err}");
                        }
                        this.kept_as(way, written.is_ok(), m::recovery_start_save_failed());
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn kept_as(&mut self, way: Way, done: bool, failed: &'static str) {
        if !done {
            self.copy_error = Some(failed.into());
        } else if !self.kept.contains(&way) {
            self.kept.push(way);
        }
    }

    pub fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working || !self.all_correct(cx) {
            return;
        }
        let Some(kit) = self.kit.clone() else {
            return;
        };
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let mut stored = self.stored.clone();
        task::run_in(
            window,
            cx,
            async move {
                let result = offline::activate(&core, &kit, &mut stored).await;
                let mut file = None;
                if result.is_ok() {
                    file = offline::latest(&core, &account_id)
                        .await
                        .inspect_err(|err| {
                            tracing::warn!("recovery kit: file not loaded: {err}");
                        })
                        .ok();
                }
                (stored, file, result)
            },
            |this, (stored, file, result), window, cx| {
                this.working = false;
                this.stored = stored;
                match result {
                    Ok(()) => {
                        this.active = true;
                        this.file = file;
                        this.forget_words(window, cx);
                        cx.emit(FlowEvent::Activated);
                    }
                    Err(err) => {
                        tracing::warn!("recovery kit: activating the words failed: {err}");
                        this.error = Some(failure(&err, m::offline_kit_store_failed()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    pub fn settle(&self, cx: &App) {
        if !self.active {
            return;
        }
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        recovery::mark_enabled(&core, &account_id);
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::load_profile(&core, &account_id).await });
    }

    fn forget_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.kit = None;
        self.capture = None;
        self.revealed = false;
        for state in &self.answers {
            state.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.working || self.file.is_some() {
            return;
        }
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { offline::latest(&core, &account_id).await },
            |this, result, cx| {
                this.working = false;
                match result {
                    Ok(file) => this.file = Some(file),
                    Err(err) => {
                        tracing::warn!("recovery kit: getting the file failed: {err}");
                        this.error = Some(failure(&err, m::offline_kit_file_failed()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file.as_ref().filter(|_| !self.working) else {
            return;
        };
        let bytes = file.bytes.clone();
        let chosen = cx.prompt_for_new_path(&secure::default_directory(), Some(&file.name()));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| this.save_failed(cx));
                    return;
                }
            };
            if this.update(cx, |this, cx| this.begin(cx)).is_err() {
                return;
            }
            let target = path.clone();
            let written = cx
                .background_executor()
                .spawn(async move { secure::write_private(&target, &bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.working = false;
                match written {
                    Ok(()) => this.check(path, cx),
                    Err(err) => {
                        tracing::warn!("recovery kit: saving the file failed: {err}");
                        this.save_failed(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn save_failed(&mut self, cx: &mut Context<Self>) {
        self.error = Some(m::offline_kit_save_failed().into());
        cx.notify();
    }

    pub fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working || self.file.is_none() {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(m::offline_kit_file_choose().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.check(path, cx));
        })
        .detach();
    }

    fn check(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(stored) = self.file.as_ref().map(|f| f.stored.clone()) else {
            return;
        };
        if self.working {
            return;
        }
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { offline::confirm_saved(&core, &account_id, &stored, &path).await },
            |this, result, cx| {
                this.working = false;
                match result {
                    Ok(()) => {
                        this.checked = true;
                        cx.emit(FlowEvent::Checked);
                    }
                    Err(err) => {
                        tracing::warn!("recovery kit: the saved file was not accepted: {err}");
                        this.error = Some(check_failure(&err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }
}

fn sheet(kit: &Prepared, email: &str) -> Zeroizing<Vec<u8>> {
    let style = DateStyle::current(DateFormat::Dmy, TimeFormat::H24);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    kit::build(&KitInput {
        words: kit.words(),
        email,
        created: &format_date_spelled(now, &style),
        text: &KitText::current(),
    })
}
