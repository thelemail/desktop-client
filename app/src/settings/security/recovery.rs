use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::me::Me;
use thelemail_core::recovery::kit;
use thelemail_core::recovery::phrase::{self, answered};
use thelemail_core::recovery::{self, Setup, SetupError};
use thelemail_i18n::m;
use thelemail_ui::auth::{PhraseWord, phrase_grid};
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::Checkbox;
use thelemail_ui::feedback::{Status as StatusLine, Tone};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD};
use thelemail_ui::zoom::px;

use super::codes::leave_confirm;
use crate::recovery_page::{kit_bytes, setup_message};
use crate::secure::{self, CaptureGuard};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, done_screen, error_line, pane, shell};
use crate::settings::task;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Checking,
    Unset,
    Set,
    Failed,
}

pub fn state_of(profile: &Resource<Me, ApiError>) -> State {
    let enabled = match profile {
        Resource::Loaded(me) | Resource::Refreshing(me) => me.recovery_enabled,
        Resource::Failed { data: Some(me), .. } => me.recovery_enabled,
        Resource::Failed { data: None, .. } => return State::Failed,
        Resource::NotLoaded | Resource::Loading => return State::Checking,
    };
    match enabled {
        Some(true) => State::Set,
        Some(false) => State::Unset,
        None => State::Checking,
    }
}

pub fn card(
    state: State,
    theme: Theme,
    launch: impl Fn(&mut Window, &mut App) + 'static,
    retry: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let card = SettingsCard::new("recovery-card").theme(theme);
    match state {
        State::Checking => card
            .child(
                LoadState::loading(
                    "recovery-checking",
                    m::settings_security_recovery_checking(),
                )
                .rows(1)
                .theme(theme),
            )
            .into_any_element(),
        State::Failed => card
            .child(
                LoadState::error(
                    "recovery-failed",
                    m::settings_security_recovery_load_failed(),
                )
                .on_retry(move |_, _, cx| retry(cx))
                .theme(theme),
            )
            .into_any_element(),
        State::Set => card
            .child(
                SettingsRow::new("recovery-set")
                    .icon(IconName::ShieldCheck)
                    .title_content(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(Text::new(
                                "title".into(),
                                m::settings_security_recovery_title().into(),
                            ))
                            .child(badge(m::settings_security_on(), BadgeTone::Success, theme)),
                    )
                    .description(m::settings_security_recovery_desc_set())
                    .control(
                        Button::new("recovery-regenerate")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_security_recovery_regenerate())
                            .trailing(IconName::ArrowRight)
                            .theme(theme)
                            .on_click(move |_, window, cx| launch(window, cx)),
                    )
                    .theme(theme),
            )
            .into_any_element(),
        State::Unset => card
            .child(
                SettingsRow::new("recovery-unset")
                    .icon(IconName::LifeRing)
                    .title_content(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .font_family(FONT_MONO.name)
                                    .text_size(px(10.5 * FONT_MONO.size_adjust))
                                    .text_color(theme.color(ColorToken::Warning700))
                                    .child(Text::new(
                                        "recommended".into(),
                                        m::settings_security_recovery_recommended().into(),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(Text::new(
                                        "title".into(),
                                        m::settings_security_recovery_title().into(),
                                    ))
                                    .child(badge(
                                        m::settings_security_recovery_not_set(),
                                        BadgeTone::Warning,
                                        theme,
                                    )),
                            ),
                    )
                    .description(m::settings_security_recovery_desc_unset().plain())
                    .control(
                        Button::new("recovery-setup")
                            .primary()
                            .size(Size::Sm)
                            .icon(IconName::Key)
                            .label(m::settings_security_recovery_setup())
                            .theme(theme)
                            .on_click(move |_, window, cx| launch(window, cx)),
                    )
                    .theme(theme),
            )
            .into_any_element(),
    }
}

fn badge(text: &'static str, tone: BadgeTone, theme: Theme) -> Badge {
    Badge::new("recovery-badge", text).tone(tone).theme(theme)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Why,
    Phrase,
    Confirm,
    Done,
}

pub struct RecoveryCeremony {
    account_id: String,
    email: String,
    regenerating: bool,
    step: Step,
    ack: bool,
    setup: Option<Setup>,
    generating: bool,
    generate_error: Option<SharedString>,
    revealed: bool,
    saved: bool,
    save_error: Option<&'static str>,
    quiz: Vec<usize>,
    answers: Vec<Entity<InputState>>,
    submitting: bool,
    submit_error: Option<SharedString>,
    capture: Option<CaptureGuard>,
    leaving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for RecoveryCeremony {}

impl RecoveryCeremony {
    pub fn new(
        account_id: String,
        email: String,
        regenerating: bool,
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
                            InputEvent::PressEnter { .. } => this.commit(window, cx),
                            _ => {}
                        }
                    })
                })
                .collect();
        Self {
            account_id,
            email,
            regenerating,
            step: Step::Why,
            ack: false,
            setup: None,
            generating: false,
            generate_error: None,
            revealed: false,
            saved: false,
            save_error: None,
            quiz: Vec::new(),
            answers,
            submitting: false,
            submit_error: None,
            capture: None,
            leaving: false,
            _subscriptions: subscriptions,
        }
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generating || !self.ack {
            return;
        }
        self.generating = true;
        self.generate_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move { recovery::setup_start(&core, &account_id).await },
            |this, result, window, cx| {
                this.generating = false;
                match result {
                    Ok(setup) => {
                        this.setup = Some(setup);
                        this.quiz = phrase::quiz();
                        this.revealed = false;
                        this.saved = false;
                        this.save_error = None;
                        for state in &this.answers {
                            state.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        this.step = Step::Phrase;
                    }
                    Err(SetupError::ConfirmNeeded) => {}
                    Err(err) => {
                        tracing::warn!("recovery: generating the phrase failed: {err}");
                        this.generate_error = Some(setup_message(err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.is_none() || self.revealed {
            return;
        }
        self.capture = Some(CaptureGuard::new(window));
        self.revealed = true;
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(setup) = &self.setup else {
            return;
        };
        if secure::copy_secret(&setup.phrase(), cx) {
            self.saved = true;
            self.save_error = None;
        } else {
            self.save_error = Some(m::settings_secret_copy_failed_phrase());
        }
        cx.notify();
    }

    fn download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.is_none() {
            return;
        }
        let directory = secure::default_directory();
        let chosen = cx.prompt_for_new_path(&directory, Some(kit::FILENAME));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.save_error = Some(m::recovery_start_save_failed());
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(Some(bytes)) = this.update(cx, |this, _| {
                this.setup
                    .as_ref()
                    .map(|setup| kit_bytes(setup, &this.email))
            }) else {
                return;
            };
            let written = cx
                .background_executor()
                .spawn(async move { secure::write_private(&path, &bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match written {
                    Ok(()) => {
                        this.saved = true;
                        this.save_error = None;
                    }
                    Err(err) => {
                        tracing::warn!("recovery: saving the kit failed: {err}");
                        this.save_error = Some(m::recovery_start_save_failed());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn all_correct(&self, cx: &Context<Self>) -> bool {
        let Some(setup) = &self.setup else {
            return false;
        };
        !self.quiz.is_empty()
            && self.quiz.iter().zip(&self.answers).all(|(&i, state)| {
                setup
                    .words()
                    .get(i)
                    .is_some_and(|word| answered(word, &state.read(cx).value()))
            })
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Confirm || self.submitting || !self.all_correct(cx) {
            return;
        }
        let Some(setup) = self.setup.take() else {
            return;
        };
        self.submitting = true;
        self.submit_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run_in(
            window,
            cx,
            async move {
                let result = recovery::setup_commit(&core, &setup).await;
                if result.is_ok() {
                    thelemail_core::account::load_profile(&core, &account_id).await;
                }
                (setup, result)
            },
            |this, (setup, result), window, cx| {
                this.submitting = false;
                match result {
                    Ok(()) => {
                        drop(setup);
                        this.capture = None;
                        this.step = Step::Done;
                        for state in &this.answers {
                            state.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                    }
                    Err(SetupError::ConfirmNeeded) => this.setup = Some(setup),
                    Err(err) => {
                        tracing::warn!("recovery: saving the phrase failed: {err}");
                        this.setup = Some(setup);
                        this.submit_error = Some(m::settings_ceremony_recovery_err_save().into());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        if step == Step::Confirm
            && let Some(first) = self.answers.first()
        {
            first.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        if self.setup.is_some() && self.step == Step::Phrase && self.revealed && !self.saved {
            self.leaving = true;
            cx.notify();
            return;
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.setup = None;
        self.capture = None;
        cx.emit(CeremonyEvent::Closed);
    }

    fn step_index(&self) -> usize {
        match self.step {
            Step::Why => 0,
            Step::Phrase => 1,
            Step::Confirm => 2,
            Step::Done => 3,
        }
    }

    fn why(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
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
            .child(
                Spans::new(&m::settings_ceremony_recovery_lede_zero_access())
                    .text("rc-lede-zero-access", &theme),
            )
            .child(div().child(Text::new(
                "rc-lede-spare-key".into(),
                m::settings_ceremony_recovery_lede_spare_key().into(),
            )))
            .when(self.regenerating, |el| {
                el.child(
                    Spans::new(&m::settings_ceremony_recovery_lede_regenerate())
                        .text("rc-lede-regenerate", &theme),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(point(
                        "rc-point-offline",
                        IconName::ShieldCheck,
                        m::settings_ceremony_recovery_point_offline(),
                    ))
                    .child(point(
                        "rc-point-gone",
                        IconName::TriangleExclamation,
                        m::settings_ceremony_recovery_point_gone(),
                    ))
                    .child(point(
                        "rc-point-deed",
                        IconName::Lock,
                        m::settings_ceremony_recovery_point_deed(),
                    )),
            )
            .child(
                Checkbox::new("rc-ack")
                    .checked(self.ack)
                    .label(m::settings_ceremony_recovery_ack())
                    .disabled(self.generating)
                    .theme(theme)
                    .on_change(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.ack = !this.ack;
                            cx.notify();
                        });
                    }),
            )
            .children(
                self.generate_error
                    .clone()
                    .map(|text| error_line("rc-generate-error", text, theme)),
            )
            .into_any_element()
    }

    fn phrase(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let words: Vec<SharedString> = match &self.setup {
            Some(setup) if self.revealed => setup
                .words()
                .iter()
                .map(|w| SharedString::from(w.to_string()))
                .collect(),
            _ => vec![SharedString::default(); phrase::WORDS],
        };
        let grid = phrase_grid().children(words.into_iter().enumerate().map(|(i, word)| {
            PhraseWord::new(("rc-word", i), i + 1, word)
                .shown(self.revealed)
                .theme(theme)
        }));
        let veil = theme.color(ColorToken::BgRaised);
        let reveal = this.clone();
        let cover = (!self.revealed).then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .rounded(px(RADIUS_MD))
                .bg(veil.alpha(veil.a * 0.55))
                .child(
                    Button::new("rc-reveal")
                        .tonal()
                        .icon(IconName::Eye)
                        .label(m::settings_ceremony_recovery_reveal())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = reveal.update(cx, |this, cx| this.reveal(window, cx));
                        }),
                )
                .child(
                    div()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "rc-reveal-sub".into(),
                            m::settings_ceremony_recovery_reveal_sub().into(),
                        )),
                )
        });
        let copy = this.clone();
        let download = this.clone();
        pane()
            .child(
                Spans::new(&m::settings_ceremony_recovery_instruct_write())
                    .text("rc-instruct-write", &theme),
            )
            .child(div().relative().child(grid).children(cover))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Button::new("rc-copy")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .icon(IconName::Copy)
                            .label(m::common_copy())
                            .disabled(!self.revealed)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = copy.update(cx, |this, cx| this.copy(cx));
                            }),
                    )
                    .child(
                        Button::new("rc-download")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .icon(IconName::Download)
                            .label(m::settings_ceremony_recovery_download())
                            .disabled(!self.revealed)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = download.update(cx, |this, cx| this.download(window, cx));
                            }),
                    )
                    .when(self.saved, |el| {
                        el.child(
                            StatusLine::new("rc-saved")
                                .tone(Tone::Ok)
                                .text(m::settings_ceremony_recovery_saved())
                                .theme(theme),
                        )
                    }),
            )
            .children(
                self.save_error
                    .map(|text| error_line("rc-save-error", text, theme)),
            )
            .into_any_element()
    }

    fn confirm(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let words = self.setup.as_ref().map(Setup::words);
        let rows = self
            .quiz
            .iter()
            .zip(&self.answers)
            .enumerate()
            .map(|(j, (&i, state))| {
                let value = state.read(cx).value();
                let ok = words
                    .and_then(|w| w.get(i))
                    .is_some_and(|word| answered(word, &value));
                let bad = !value.is_empty() && !ok;
                let label = m::settings_ceremony_recovery_word_n(i + 1);
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(84.0))
                            .flex_none()
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.0 * FONT_MONO.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(label.clone()),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            TextField::new(("rc-quiz", j), state)
                                .mono()
                                .label(label)
                                .invalid(bad)
                                .disabled(self.submitting)
                                .theme(theme),
                        ),
                    )
                    .child(div().w(px(16.0)).flex_none().when(ok || bad, |el| {
                        el.child(
                            Icon::hidden(if ok { IconName::Check } else { IconName::Xmark })
                                .size(16.0)
                                .color(theme.color(if ok {
                                    ColorToken::Success700
                                } else {
                                    ColorToken::Danger700
                                })),
                        )
                    }))
            });
        pane()
            .child(div().child(Text::new(
                "rc-instruct-confirm".into(),
                m::settings_ceremony_recovery_instruct_confirm().into(),
            )))
            .child(div().flex().flex_col().gap(px(10.0)).children(rows))
            .child(
                div().child(
                    Button::new("rc-show-again")
                        .ghost()
                        .size(Size::Sm)
                        .icon(IconName::Eye)
                        .label(m::settings_ceremony_recovery_show_again())
                        .disabled(self.submitting)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.go(Step::Phrase, window, cx));
                        }),
                ),
            )
            .children(
                self.submit_error
                    .clone()
                    .map(|text| error_line("rc-submit-error", text, theme)),
            )
            .into_any_element()
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let neutral = |id: &'static str, label: &'static str| {
            Button::new(id)
                .variant(Variant::Neutral)
                .label(label)
                .disabled(self.submitting)
                .theme(theme)
        };
        let primary = |id: &'static str, label: &'static str, enabled: bool| {
            Button::new(id)
                .primary()
                .label(label)
                .disabled(!enabled)
                .theme(theme)
        };
        let back = |to: Step| {
            let this = this.clone();
            neutral("rc-back", m::common_back())
                .icon(IconName::ArrowLeft)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.go(to, window, cx));
                })
                .into_any_element()
        };
        match self.step {
            Step::Why => {
                let cancel = this.clone();
                let go = this.clone();
                vec![
                    neutral("rc-cancel", m::common_cancel())
                        .on_click(move |_, _, cx| {
                            let _ = cancel.update(cx, |this, cx| this.close(cx));
                        })
                        .into_any_element(),
                    primary(
                        "rc-generate",
                        if self.generating {
                            m::settings_ceremony_recovery_generating()
                        } else {
                            m::settings_ceremony_recovery_generate()
                        },
                        self.ack && !self.generating,
                    )
                    .trailing(IconName::ArrowRight)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.generate(window, cx));
                    })
                    .into_any_element(),
                ]
            }
            Step::Phrase => {
                let go = this.clone();
                vec![
                    back(Step::Why),
                    primary(
                        "rc-written",
                        m::settings_ceremony_recovery_written_down(),
                        self.revealed,
                    )
                    .trailing(IconName::ArrowRight)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.go(Step::Confirm, window, cx));
                    })
                    .into_any_element(),
                ]
            }
            Step::Confirm => {
                let go = this.clone();
                vec![
                    back(Step::Phrase),
                    primary(
                        "rc-commit",
                        if self.submitting {
                            m::settings_ceremony_recovery_saving()
                        } else {
                            m::settings_ceremony_recovery_confirm_finish()
                        },
                        self.all_correct(cx) && !self.submitting,
                    )
                    .trailing(IconName::Check)
                    .on_click(move |_, window, cx| {
                        let _ = go.update(cx, |this, cx| this.commit(window, cx));
                    })
                    .into_any_element(),
                ]
            }
            Step::Done => {
                let done = this.clone();
                vec![
                    primary("rc-done", m::common_done(), true)
                        .on_click(move |_, _, cx| {
                            let _ = done.update(cx, |_, cx| cx.emit(CeremonyEvent::Completed));
                        })
                        .into_any_element(),
                ]
            }
        }
    }
}

impl Render for RecoveryCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = match self.step {
            Step::Why => self.why(theme, cx),
            Step::Phrase => self.phrase(theme, cx),
            Step::Confirm => self.confirm(theme, cx),
            Step::Done => done_screen(
                IconName::ShieldCheck,
                m::settings_ceremony_recovery_done_title(),
                m::settings_ceremony_recovery_done_desc(),
                theme,
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(
                        Icon::hidden(IconName::Lock)
                            .size(15.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    )
                    .child(Text::new(
                        "rc-done-reminder".into(),
                        m::settings_ceremony_recovery_done_reminder().into(),
                    )),
            )
            .into_any_element(),
        };
        let footer = self.footer(theme, cx);
        let this = cx.weak_entity();
        let close = this.clone();
        let mut dialog = shell(
            "recovery-ceremony",
            IconName::LifeRing,
            m::settings_ceremony_recovery_eyebrow(),
            m::settings_ceremony_recovery_title(),
            Some((
                vec![
                    m::settings_ceremony_recovery_step_why(),
                    m::settings_ceremony_recovery_step_phrase(),
                    m::settings_ceremony_recovery_step_confirm(),
                    m::settings_ceremony_recovery_step_done(),
                ],
                self.step_index(),
            )),
            theme,
        )
        .child(body)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.request_close(cx));
        });
        for item in footer {
            dialog = dialog.footer(item);
        }
        let stay = this.clone();
        let leave = this.clone();
        div().child(dialog).when(self.leaving, |el| {
            el.child(leave_confirm(
                "rc-leave",
                m::settings_secret_leave_recovery(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn me(enabled: Option<bool>) -> Me {
        let mut me: Me = serde_json::from_value(serde_json::json!({
            "accountId": "a",
            "email": "ada@thelemail.test",
            "status": "active",
            "createdAt": "2026-01-01T00:00:00Z",
            "keyFingerprint": "ab",
            "keyVersion": 1
        }))
        .expect("me");
        me.recovery_enabled = enabled;
        me
    }

    #[test]
    fn the_card_follows_the_profile() {
        assert_eq!(state_of(&Resource::NotLoaded), State::Checking);
        assert_eq!(state_of(&Resource::Loaded(me(Some(true)))), State::Set);
        assert_eq!(state_of(&Resource::Loaded(me(Some(false)))), State::Unset);
        assert_eq!(
            state_of(&Resource::Failed {
                error: ApiError::SessionLost,
                data: None
            }),
            State::Failed
        );
        assert_eq!(
            state_of(&Resource::Failed {
                error: ApiError::SessionLost,
                data: Some(me(Some(true)))
            }),
            State::Set
        );
    }
}
