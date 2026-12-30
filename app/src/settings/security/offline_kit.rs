use std::path::PathBuf;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::api::recovery_kits::{Phase, Status};
use thelemail_core::recovery::offline::{self, KitFile, OfflineError, Prepared};
use thelemail_core::recovery::phrase;
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Status as StatusLine, Tone};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::codes::leave_confirm;
use super::phrase::{quiz_passed, quiz_rows, words_panel};
use super::{Ctx, SecurityEvent, date_style, fmt_date};
use crate::account_head::blocked_message;
use crate::secure::{self, CaptureGuard};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, Kind, done_screen, pane, shell};
use crate::settings::task;

pub struct OfflineKit {
    ctx: Ctx,
    status: Option<Status>,
    loading: bool,
    failed: bool,
    removing: bool,
    remove_busy: bool,
    remove_error: Option<&'static str>,
    _load: Option<Task<()>>,
    _ceremony: Option<Subscription>,
}

impl EventEmitter<SecurityEvent> for OfflineKit {}

impl OfflineKit {
    pub fn new(ctx: Ctx, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            ctx,
            status: None,
            loading: false,
            failed: false,
            removing: false,
            remove_busy: false,
            remove_error: None,
            _load: None,
            _ceremony: None,
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        self.loading = true;
        cx.notify();
        self._load = Some(task::run(
            cx,
            async move { offline::status(&core, &account_id).await },
            |this, result, cx| {
                this.loading = false;
                match result {
                    Ok(status) => {
                        this.status = Some(status);
                        this.failed = false;
                    }
                    Err(err) => {
                        tracing::warn!("offline kit: loading the status failed: {err}");
                        this.failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn launch(&mut self, start: Start, window: &mut Window, cx: &mut Context<Self>) {
        let account_id = self.ctx.account_id.clone();
        let view = cx.new(|cx| OfflineKitCeremony::new(account_id, start, window, cx));
        self._ceremony = Some(cx.subscribe(&view, |this, _, _: &CeremonyEvent, cx| {
            this.load(cx);
            cx.emit(SecurityEvent::Touched);
        }));
        self.ctx
            .host
            .clone()
            .update(cx, |host, cx| host.launch(Kind::OfflineKit, view, cx));
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.remove_busy {
            return;
        }
        self.remove_busy = true;
        self.remove_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { offline::remove(&core, &account_id).await },
            |this, result, cx| {
                this.remove_busy = false;
                match result {
                    Ok(()) => {
                        this.removing = false;
                        this.load(cx);
                        cx.emit(SecurityEvent::Touched);
                    }
                    Err(OfflineError::ConfirmNeeded) => {}
                    Err(err) => {
                        tracing::warn!("offline kit: removing failed: {err}");
                        this.remove_error = Some(m::offline_kit_remove_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn row(&self, status: &Status, theme: Theme, cx: &mut Context<Self>) -> SettingsRow {
        let phase = status.phase();
        let row = SettingsRow::new("offline-kit")
            .icon(IconName::Archive)
            .theme(theme);
        let checked_at = status.latest.as_ref().and_then(|p| p.checked_at.as_deref());
        let (badge, desc, cta, start): (_, SharedString, _, _) = match phase {
            Phase::Unavailable => {
                return row
                    .title(m::offline_kit_title())
                    .description(m::offline_kit_desc_unavailable());
            }
            Phase::None => (
                None,
                m::offline_kit_desc_none().into(),
                m::offline_kit_cta_make(),
                Start::Make { replacing: false },
            ),
            Phase::Unchecked => (
                Some((m::offline_kit_status_unchecked(), BadgeTone::Warning)),
                m::offline_kit_desc_unchecked().into(),
                m::offline_kit_cta_check(),
                Start::File,
            ),
            Phase::Checked => (
                Some((m::offline_kit_status_checked(), BadgeTone::Success)),
                m::offline_kit_desc_checked(fmt_date(
                    checked_at,
                    &date_style(&self.ctx.account_id, cx),
                ))
                .into(),
                m::offline_kit_cta_again(),
                Start::File,
            ),
            Phase::Refresh => (
                Some((m::offline_kit_status_refresh(), BadgeTone::Warning)),
                m::offline_kit_desc_refresh().into(),
                m::offline_kit_cta_refresh(),
                Start::File,
            ),
            Phase::Replace => (
                Some((m::offline_kit_status_replace(), BadgeTone::Warning)),
                m::offline_kit_desc_replace().into(),
                m::offline_kit_cta_replace(),
                Start::Make { replacing: true },
            ),
        };
        let this = cx.weak_entity();
        row.title_content(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(Text::new("title".into(), m::offline_kit_title().into()))
                .children(badge.map(|(text, tone)| {
                    Badge::new("offline-kit-badge", text)
                        .tone(tone)
                        .theme(theme)
                })),
        )
        .description(desc)
        .control(
            Button::new("offline-kit-launch")
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(cta)
                .trailing(IconName::Right)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.launch(start, window, cx));
                }),
        )
    }

    fn manage(&self, phase: Phase, theme: Theme, cx: &mut Context<Self>) -> SettingsRow {
        let replace = cx.weak_entity();
        let remove = cx.weak_entity();
        SettingsRow::new("offline-kit-manage")
            .title(m::offline_kit_manage())
            .description(m::offline_kit_manage_desc())
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(phase != Phase::Replace, |el| {
                        el.child(
                            Button::new("offline-kit-replace")
                                .variant(Variant::Neutral)
                                .size(Size::Sm)
                                .label(m::offline_kit_cta_replace())
                                .theme(theme)
                                .on_click(move |_, window, cx| {
                                    let _ = replace.update(cx, |this, cx| {
                                        this.launch(Start::Make { replacing: true }, window, cx);
                                    });
                                }),
                        )
                    })
                    .child(
                        Button::new("offline-kit-remove")
                            .variant(Variant::Danger)
                            .size(Size::Sm)
                            .icon(IconName::Trash)
                            .label(m::common_remove())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = remove.update(cx, |this, cx| {
                                    this.removing = true;
                                    this.remove_error = None;
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .theme(theme)
    }

    fn remove_dialog(&self, theme: Theme, cx: &mut Context<Self>) -> ConfirmDialog {
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        ConfirmDialog::new(
            "offline-kit-remove-confirm",
            m::offline_kit_remove_title(),
            m::common_remove(),
        )
        .open(true)
        .danger()
        .icon(IconName::Trash)
        .busy(self.remove_busy)
        .error(self.remove_error)
        .theme(theme)
        .child(div().child(Text::new(
            "offline-kit-remove-body".into(),
            m::offline_kit_remove_body().into(),
        )))
        .on_confirm(move |_, cx| {
            let _ = confirm.update(cx, |this, cx| this.remove(cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| {
                if !this.remove_busy {
                    this.removing = false;
                    cx.notify();
                }
            });
        })
    }
}

impl Render for OfflineKit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let mut card = SettingsCard::new("offline-kit-card").theme(theme);
        if self.failed {
            let retry = cx.weak_entity();
            card = card.child(
                LoadState::error("offline-kit-failed", m::offline_kit_load_failed())
                    .retrying(self.loading)
                    .on_retry(move |_, _, cx| {
                        let _ = retry.update(cx, |this, cx| this.load(cx));
                    })
                    .theme(theme),
            );
        } else if self.status.is_none() {
            card = card.child(
                LoadState::loading("offline-kit-loading", m::offline_kit_loading())
                    .rows(1)
                    .theme(theme),
            );
        }
        if let Some(status) = &self.status {
            card = card.child(self.row(status, theme, cx));
            let phase = status.phase();
            if !matches!(phase, Phase::Unavailable | Phase::None) {
                card = card.child(self.manage(phase, theme, cx));
            }
        }
        div()
            .child(card)
            .when(self.removing, |el| el.child(self.remove_dialog(theme, cx)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Make { replacing: bool },
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Why,
    Words,
    Confirm,
    File,
    Done,
}

impl Step {
    fn label(self) -> &'static str {
        match self {
            Self::Why => m::settings_ceremony_recovery_step_why(),
            Self::Words => m::offline_kit_step_words(),
            Self::Confirm => m::settings_ceremony_recovery_step_confirm(),
            Self::File => m::offline_kit_step_file(),
            Self::Done => m::settings_ceremony_recovery_step_done(),
        }
    }
}

impl Start {
    fn steps(self) -> &'static [Step] {
        match self {
            Self::Make { .. } => &[
                Step::Why,
                Step::Words,
                Step::Confirm,
                Step::File,
                Step::Done,
            ],
            Self::File => &[Step::File, Step::Done],
        }
    }
}

pub struct OfflineKitCeremony {
    account_id: String,
    start: Start,
    step: Step,
    kit: Option<Prepared>,
    file: Option<KitFile>,
    revealed: bool,
    copied: bool,
    quiz: Vec<usize>,
    answers: Vec<Entity<InputState>>,
    working: bool,
    error: Option<SharedString>,
    capture: Option<CaptureGuard>,
    leaving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for OfflineKitCeremony {}

fn failure(err: &OfflineError, fallback: &'static str) -> Option<SharedString> {
    match err {
        OfflineError::ConfirmNeeded => None,
        OfflineError::Head(blocked) => Some(blocked_message(*blocked).into()),
        OfflineError::Locked => Some(m::settings_ceremony_recovery_err_locked().into()),
        _ => Some(fallback.into()),
    }
}

fn check_failure(err: &OfflineError) -> Option<SharedString> {
    match err {
        OfflineError::OtherFile => Some(m::offline_kit_err_other().into()),
        OfflineError::OlderFile => Some(m::offline_kit_err_older().into()),
        OfflineError::File(_) | OfflineError::Refused(_) => {
            Some(m::offline_kit_err_damaged().into())
        }
        _ => failure(err, m::offline_kit_err_check()),
    }
}

impl OfflineKitCeremony {
    pub fn new(
        account_id: String,
        start: Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let answers: Vec<_> = (0..phrase::QUIZ)
            .map(|_| cx.new(|cx| InputState::new(window, cx)))
            .collect();
        let subscriptions =
            answers
                .iter()
                .map(|state| {
                    cx.subscribe_in(state, window, |this, _, event: &InputEvent, window, cx| {
                        match event {
                            InputEvent::Change => cx.notify(),
                            InputEvent::PressEnter { .. } => this.store(window, cx),
                            _ => {}
                        }
                    })
                })
                .collect();
        let mut this = Self {
            account_id,
            start,
            step: start.steps()[0],
            kit: None,
            file: None,
            revealed: false,
            copied: false,
            quiz: Vec::new(),
            answers,
            working: false,
            error: None,
            capture: None,
            leaving: false,
            _subscriptions: subscriptions,
        };
        if start == Start::File {
            this.fetch(cx);
        }
        this
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        self.working = true;
        self.error = None;
        cx.notify();
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        if self.kit.is_some() {
            self.go(Step::Words, window, cx);
            return;
        }
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { offline::prepare(&core, &account_id).await },
            |this, result, cx| {
                this.working = false;
                match result {
                    Ok(kit) => {
                        this.quiz = phrase::quiz(offline::WORDS);
                        this.kit = Some(kit);
                        this.step = Step::Words;
                    }
                    Err(err) => {
                        tracing::warn!("offline kit: making the kit failed: {err}");
                        this.error = failure(&err, m::offline_kit_create_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kit.is_some() && !self.revealed {
            self.capture = Some(CaptureGuard::new(window));
            self.revealed = true;
            cx.notify();
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(kit) = &self.kit else {
            return;
        };
        self.copied = secure::copy_secret(&kit.phrase(), cx);
        self.error = (!self.copied).then(|| m::settings_secret_copy_failed_phrase().into());
        cx.notify();
    }

    fn all_correct(&self, cx: &App) -> bool {
        quiz_passed(
            &self.quiz,
            &self.answers,
            self.kit.as_ref().map(Prepared::words),
            cx,
        )
    }

    fn store(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Confirm || self.working || !self.all_correct(cx) {
            return;
        }
        let Some(kit) = self.kit.take() else {
            return;
        };
        self.begin(cx);
        let core = cx.global::<Services>().core().clone();
        task::run_in(
            window,
            cx,
            async move {
                let result = offline::store(&core, &kit).await;
                (kit, result)
            },
            |this, (kit, result), window, cx| {
                this.working = false;
                match result {
                    Ok(file) => {
                        drop(kit);
                        this.capture = None;
                        for state in &this.answers {
                            state.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        this.file = Some(file);
                        this.step = Step::File;
                    }
                    Err(err) => {
                        tracing::warn!("offline kit: storing the kit failed: {err}");
                        this.kit = Some(kit);
                        this.error = failure(&err, m::offline_kit_store_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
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
                        tracing::warn!("offline kit: getting the file failed: {err}");
                        this.error = failure(&err, m::offline_kit_file_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                        tracing::warn!("offline kit: saving the file failed: {err}");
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

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                    Ok(()) => this.step = Step::Done,
                    Err(err) => {
                        tracing::warn!("offline kit: the saved file was not accepted: {err}");
                        this.error = check_failure(&err);
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.error = None;
        if step == Step::Confirm
            && let Some(first) = self.answers.first()
        {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.working && self.step == Step::Confirm {
            return;
        }
        if self.kit.is_some() && self.revealed {
            self.leaving = true;
            cx.notify();
            return;
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.kit = None;
        self.capture = None;
        cx.emit(if self.step == Step::Done {
            CeremonyEvent::Completed
        } else {
            CeremonyEvent::Closed
        });
    }

    fn note(&self, id: &'static str, hint: &'static str, theme: Theme) -> StatusLine {
        let (tone, text) = match &self.error {
            Some(error) => (Tone::Bad, error.clone()),
            None => (Tone::Hint, hint.into()),
        };
        StatusLine::new(id)
            .slot()
            .tone(tone)
            .text(text)
            .theme(theme)
    }

    fn why(&self, theme: Theme) -> AnyElement {
        let point = |id: &'static str, icon: IconName, text: &'static str| {
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(
                    div().pt(px(2.0)).child(
                        Icon::hidden(icon)
                            .size(16.0)
                            .color(theme.color(ColorToken::Pine700)),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Text::new(id.into(), text.into())),
                )
        };
        pane()
            .child(Spans::new(&m::offline_kit_why_lede()).text("ok-lede", &theme))
            .when(self.start == Start::Make { replacing: true }, |el| {
                el.child(div().child(Text::new(
                    "ok-replace".into(),
                    m::offline_kit_why_replace().into(),
                )))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(point(
                        "ok-point-apart",
                        IconName::Warning,
                        m::offline_kit_point_apart(),
                    ))
                    .child(point(
                        "ok-point-keys",
                        IconName::Passkey,
                        m::offline_kit_point_keys(),
                    ))
                    .child(point(
                        "ok-point-phrase",
                        IconName::Support,
                        m::offline_kit_point_phrase(),
                    )),
            )
            .child(self.note("ok-why-note", "", theme))
            .into_any_element()
    }

    fn words(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let reveal = cx.weak_entity();
        let copy = cx.weak_entity();
        let cover = (!self.revealed).then(|| {
            Button::new("ok-reveal")
                .tonal()
                .icon(IconName::Eye)
                .label(m::offline_kit_words_reveal())
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = reveal.update(cx, |this, cx| this.reveal(window, cx));
                })
                .into_any_element()
        });
        pane()
            .child(Spans::new(&m::offline_kit_words_instruct()).text("ok-instruct", &theme))
            .child(words_panel(
                "ok-word",
                offline::WORDS,
                self.kit.as_ref().map(Prepared::words),
                cover,
                theme,
            ))
            .child(
                div().flex().child(
                    Button::new("ok-copy")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .icon(if self.copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        })
                        .label(m::common_copy())
                        .disabled(!self.revealed)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = copy.update(cx, |this, cx| this.copy(cx));
                        }),
                ),
            )
            .child(self.note(
                "ok-words-note",
                m::settings_ceremony_recovery_reveal_sub(),
                theme,
            ))
            .into_any_element()
    }

    fn confirm(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let again = cx.weak_entity();
        pane()
            .child(div().child(Text::new(
                "ok-instruct-confirm".into(),
                m::offline_kit_words_confirm().into(),
            )))
            .child(quiz_rows(
                "ok-quiz",
                &self.quiz,
                &self.answers,
                self.kit.as_ref().map(Prepared::words),
                self.working,
                theme,
                cx,
            ))
            .child(
                div().flex().child(
                    Button::new("ok-show-again")
                        .ghost()
                        .size(Size::Sm)
                        .icon(IconName::Eye)
                        .label(m::offline_kit_words_again())
                        .disabled(self.working)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = again.update(cx, |this, cx| this.go(Step::Words, window, cx));
                        }),
                ),
            )
            .child(self.note("ok-confirm-note", "", theme))
            .into_any_element()
    }

    fn file(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let choose = cx.weak_entity();
        let retry = cx.weak_entity();
        let note = match (self.working, self.file.is_some()) {
            (true, held) => StatusLine::new("ok-file-note")
                .slot()
                .tone(Tone::Busy)
                .text(if held {
                    m::offline_kit_file_checking()
                } else {
                    m::offline_kit_file_preparing()
                })
                .theme(theme),
            (false, true) => self.note("ok-file-note", m::offline_kit_file_hint(), theme),
            (false, false) => self.note("ok-file-note", "", theme),
        };
        pane()
            .child(div().child(Text::new(
                "ok-instruct-file".into(),
                m::offline_kit_file_instruct().into(),
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Button::new("ok-choose")
                            .variant(Variant::Neutral)
                            .icon(IconName::Archive)
                            .label(m::offline_kit_file_choose())
                            .disabled(self.working || self.file.is_none())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = choose.update(cx, |this, cx| this.choose(window, cx));
                            }),
                    )
                    .when(!self.working && self.file.is_none(), |el| {
                        el.child(
                            Button::new("ok-retry")
                                .variant(Variant::Neutral)
                                .label(m::common_retry())
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    let _ = retry.update(cx, |this, cx| this.fetch(cx));
                                }),
                        )
                    }),
            )
            .child(note)
            .into_any_element()
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> [Option<AnyElement>; 2] {
        let this = cx.weak_entity();
        let neutral = |id: &'static str, label: &'static str| {
            Button::new(id)
                .variant(Variant::Neutral)
                .label(label)
                .theme(theme)
        };
        let primary = |id: &'static str, label: &'static str| {
            Button::new(id).primary().label(label).theme(theme)
        };
        let back = |to: Step| {
            let this = this.clone();
            neutral("ok-back", m::common_back())
                .icon(IconName::Back)
                .disabled(self.working)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.go(to, window, cx));
                })
                .into_any_element()
        };
        let leave = this.clone();
        let next = this.clone();
        match self.step {
            Step::Why => [
                Some(
                    neutral("ok-cancel", m::common_cancel())
                        .on_click(move |_, _, cx| {
                            let _ = leave.update(cx, |this, cx| this.request_close(cx));
                        })
                        .into_any_element(),
                ),
                Some(
                    primary("ok-make", m::offline_kit_start())
                        .busy(self.working)
                        .busy_label(m::settings_ceremony_recovery_generating())
                        .on_click(move |_, window, cx| {
                            let _ = next.update(cx, |this, cx| this.make(window, cx));
                        })
                        .into_any_element(),
                ),
            ],
            Step::Words => [
                Some(back(Step::Why)),
                Some(
                    primary("ok-written", m::settings_ceremony_recovery_written_down())
                        .disabled(!self.revealed)
                        .on_click(move |_, window, cx| {
                            let _ = next.update(cx, |this, cx| this.go(Step::Confirm, window, cx));
                        })
                        .into_any_element(),
                ),
            ],
            Step::Confirm => [
                Some(back(Step::Words)),
                Some(
                    primary("ok-store", m::common_continue())
                        .busy(self.working)
                        .busy_label(m::settings_ceremony_recovery_saving())
                        .disabled(!self.working && !self.all_correct(cx))
                        .on_click(move |_, window, cx| {
                            let _ = next.update(cx, |this, cx| this.store(window, cx));
                        })
                        .into_any_element(),
                ),
            ],
            Step::File => [
                Some(
                    neutral("ok-later", m::offline_kit_file_later())
                        .on_click(move |_, _, cx| {
                            let _ = leave.update(cx, |this, cx| this.request_close(cx));
                        })
                        .into_any_element(),
                ),
                Some(
                    primary("ok-save", m::offline_kit_file_save())
                        .busy(self.working && self.file.is_some())
                        .busy_label(m::offline_kit_file_checking())
                        .disabled(self.file.is_none())
                        .on_click(move |_, window, cx| {
                            let _ = next.update(cx, |this, cx| this.save(window, cx));
                        })
                        .into_any_element(),
                ),
            ],
            Step::Done => [
                None,
                Some(
                    primary("ok-done", m::common_done())
                        .on_click(move |_, _, cx| {
                            let _ = next.update(cx, |this, cx| this.close(cx));
                        })
                        .into_any_element(),
                ),
            ],
        }
    }
}

impl Render for OfflineKitCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = match self.step {
            Step::Why => self.why(theme),
            Step::Words => self.words(theme, cx),
            Step::Confirm => self.confirm(theme, cx),
            Step::File => self.file(theme, cx),
            Step::Done => done_screen(
                IconName::Check,
                m::offline_kit_done_title(),
                m::offline_kit_done_desc(),
                theme,
            )
            .into_any_element(),
        };
        let steps = self.start.steps();
        let at = steps.iter().position(|s| *s == self.step).unwrap_or(0);
        let close = cx.weak_entity();
        let mut dialog = shell(
            "offline-kit-ceremony",
            IconName::Archive,
            m::settings_ceremony_recovery_eyebrow(),
            m::offline_kit_title(),
            Some((steps.iter().map(|s| s.label()).collect(), at)),
            theme,
        )
        .child(body)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.request_close(cx));
        });
        for item in self.footer(theme, cx).into_iter().flatten() {
            dialog = dialog.footer(item);
        }
        let stay = cx.weak_entity();
        let leave = cx.weak_entity();
        div().child(dialog).when(self.leaving, |el| {
            el.child(leave_confirm(
                "ok-leave",
                m::offline_kit_leave(),
                theme,
                move |_, cx| {
                    let _ = stay.update(cx, |this, cx| {
                        this.leaving = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = leave.update(cx, |this, cx| this.close(cx));
                },
            ))
        })
    }
}
