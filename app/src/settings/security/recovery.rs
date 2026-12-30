use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::account;
use thelemail_core::api::ApiError;
use thelemail_core::api::me::Me;
use thelemail_core::api::recovery_kits::{Phase, Status};
use thelemail_core::recovery::offline::{self, OfflineError};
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
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::codes::leave_confirm;
use super::phrase::{quiz_rows, words_panel};
use super::{Ctx, SecurityEvent, date_style, fmt_date};
use crate::kit_flow::{FlowEvent, KitFlow, Way};
use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, Kind, done_screen, pane, shell};
use crate::settings::task;

fn recovery_enabled(profile: &Resource<Me, ApiError>) -> Option<bool> {
    match profile {
        Resource::Loaded(me)
        | Resource::Refreshing(me)
        | Resource::Failed { data: Some(me), .. } => me.recovery_enabled,
        _ => None,
    }
}

pub struct RecoveryCard {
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

impl EventEmitter<SecurityEvent> for RecoveryCard {}

impl RecoveryCard {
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
                        tracing::warn!("recovery kit: loading the status failed: {err}");
                        this.failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn launch(&mut self, start: Start, window: &mut Window, cx: &mut Context<Self>) {
        let (account_id, email) = (self.ctx.account_id.clone(), self.ctx.email.clone());
        let view = cx.new(|cx| RecoveryCeremony::new(account_id, email, start, window, cx));
        self._ceremony = Some(cx.subscribe(&view, |this, _, _: &CeremonyEvent, cx| {
            this.load(cx);
            cx.emit(SecurityEvent::Touched);
        }));
        self.ctx
            .host
            .clone()
            .update(cx, |host, cx| host.launch(Kind::Recovery, view, cx));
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
                        this.retry(cx);
                        cx.emit(SecurityEvent::Touched);
                    }
                    Err(OfflineError::ConfirmNeeded) => {}
                    Err(err) => {
                        tracing::warn!("recovery kit: removing failed: {err}");
                        this.remove_error = Some(m::offline_kit_remove_failed());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn phase(&self, cx: &App) -> Option<Phase> {
        let enabled = recovery_enabled(&self.ctx.profile(cx))?;
        self.status.as_ref().map(|status| status.phase(enabled))
    }

    fn unknown(&self, cx: &App) -> bool {
        self.failed || matches!(self.ctx.profile(cx), Resource::Failed { data: None, .. })
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.load(cx);
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::load_profile(&core, &account_id).await });
    }

    fn row(&self, phase: Phase, theme: Theme, cx: &mut Context<Self>) -> SettingsRow {
        let make = Start::Make {
            replacing: phase != Phase::None,
        };
        let (badge, desc, cta, start): (_, SharedString, _, _) = match phase {
            Phase::Unavailable => {
                return SettingsRow::new("recovery-row")
                    .icon(IconName::Support)
                    .title(m::settings_security_recovery_title())
                    .description(m::offline_kit_desc_unavailable())
                    .theme(theme);
            }
            Phase::None => (
                (m::settings_security_recovery_not_set(), BadgeTone::Warning),
                m::settings_security_recovery_desc_unset().plain().into(),
                m::settings_security_recovery_setup(),
                make,
            ),
            Phase::Phrase => (
                (m::settings_security_on(), BadgeTone::Success),
                m::offline_kit_desc_phrase().into(),
                m::offline_kit_cta_make(),
                make,
            ),
            Phase::Offline => (
                (m::offline_kit_status_offline(), BadgeTone::Warning),
                m::offline_kit_desc_offline().into(),
                m::offline_kit_cta_replace(),
                make,
            ),
            Phase::Unchecked => (
                (m::offline_kit_status_unchecked(), BadgeTone::Warning),
                m::offline_kit_desc_unchecked().into(),
                m::offline_kit_cta_check(),
                Start::File,
            ),
            Phase::Checked => (
                (m::offline_kit_status_checked(), BadgeTone::Success),
                m::offline_kit_desc_checked(fmt_date(
                    self.status
                        .as_ref()
                        .and_then(|s| s.latest.as_ref())
                        .and_then(|p| p.checked_at.as_deref()),
                    &date_style(&self.ctx.account_id, cx),
                ))
                .into(),
                m::offline_kit_cta_again(),
                Start::File,
            ),
            Phase::Refresh => (
                (m::offline_kit_status_refresh(), BadgeTone::Warning),
                m::offline_kit_desc_refresh().into(),
                m::offline_kit_cta_refresh(),
                Start::File,
            ),
            Phase::Replace => (
                (m::offline_kit_status_replace(), BadgeTone::Warning),
                m::offline_kit_desc_replace().into(),
                m::offline_kit_cta_replace(),
                make,
            ),
        };
        let this = cx.weak_entity();
        let launch = Button::new("recovery-launch")
            .size(Size::Sm)
            .label(cta)
            .theme(theme)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.launch(start, window, cx));
            });
        SettingsRow::new("recovery-row")
            .icon(IconName::Support)
            .title_content(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(Text::new(
                        "title".into(),
                        m::settings_security_recovery_title().into(),
                    ))
                    .child(
                        Badge::new("recovery-badge", badge.0)
                            .tone(badge.1)
                            .theme(theme),
                    ),
            )
            .description(desc)
            .control(if phase == Phase::None {
                launch.primary()
            } else {
                launch.variant(Variant::Neutral).trailing(IconName::Right)
            })
            .theme(theme)
    }

    fn manage(&self, phase: Phase, theme: Theme, cx: &mut Context<Self>) -> SettingsRow {
        let replace = cx.weak_entity();
        let remove = cx.weak_entity();
        SettingsRow::new("recovery-manage")
            .title(m::offline_kit_manage())
            .description(m::offline_kit_manage_desc())
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(!matches!(phase, Phase::Replace | Phase::Offline), |el| {
                        el.child(
                            Button::new("recovery-replace")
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
                        Button::new("recovery-remove")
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
            "recovery-remove-confirm",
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
            "recovery-remove-body".into(),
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

impl Render for RecoveryCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let mut card = SettingsCard::new("recovery-card").theme(theme);
        let phase = self.phase(cx);
        if self.unknown(cx) {
            let retry = cx.weak_entity();
            card = card.child(
                LoadState::error(
                    "recovery-failed",
                    m::settings_security_recovery_load_failed(),
                )
                .retrying(self.loading)
                .on_retry(move |_, _, cx| {
                    let _ = retry.update(cx, |this, cx| this.retry(cx));
                })
                .theme(theme),
            );
        } else if phase.is_none() {
            card = card.child(
                LoadState::loading(
                    "recovery-checking",
                    m::settings_security_recovery_checking(),
                )
                .rows(1)
                .theme(theme),
            );
        }
        if let Some(phase) = phase {
            card = card.child(self.row(phase, theme, cx));
            if !matches!(phase, Phase::Unavailable | Phase::None | Phase::Phrase) {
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
            Self::Why => m::offline_kit_step_why(),
            Self::Words => m::offline_kit_step_words(),
            Self::Confirm => m::offline_kit_step_confirm(),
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

pub struct RecoveryCeremony {
    start: Start,
    step: Step,
    flow: Entity<KitFlow>,
    blocked: bool,
    leaving: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for RecoveryCeremony {}

impl RecoveryCeremony {
    pub fn new(
        account_id: String,
        email: String,
        start: Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let flow = cx.new(|cx| KitFlow::new(account_id, email, window, cx));
        let subscriptions = vec![
            cx.observe(&flow, |_, _, cx| cx.notify()),
            cx.subscribe_in(&flow, window, |this, flow, event, window, cx| {
                match event {
                    FlowEvent::Prepared => {
                        this.blocked = false;
                        this.step = Step::Words;
                    }
                    FlowEvent::Blocked => this.blocked = true,
                    FlowEvent::Submitted => {
                        if this.step == Step::Confirm {
                            flow.update(cx, |flow, cx| flow.activate(window, cx));
                        }
                    }
                    FlowEvent::Activated => {
                        this.step = Step::File;
                        flow.update(cx, |flow, cx| {
                            flow.settle(cx);
                            flow.load(cx);
                        });
                    }
                    FlowEvent::Checked => this.step = Step::Done,
                }
                cx.notify();
            }),
        ];
        if start == Start::File {
            flow.update(cx, |flow, cx| flow.load(cx));
        }
        Self {
            start,
            step: start.steps()[0],
            flow,
            blocked: false,
            leaving: false,
            _subscriptions: subscriptions,
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.flow.update(cx, |flow, cx| {
            flow.clear_error(cx);
            if step == Step::Confirm {
                flow.focus_quiz(window, cx);
            }
        });
        cx.notify();
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        let flow = self.flow.read(cx);
        if flow.is_working() && self.step == Step::Confirm {
            return;
        }
        if flow.is_revealed() {
            self.leaving = true;
            cx.notify();
            return;
        }
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(if self.step == Step::Done {
            CeremonyEvent::Completed
        } else {
            CeremonyEvent::Closed
        });
    }

    fn note(&self, id: &'static str, hint: &'static str, theme: Theme, cx: &App) -> StatusLine {
        let (tone, text) = match self.flow.read(cx).error() {
            Some(error) => (Tone::Bad, error.clone()),
            None => (Tone::Hint, hint.into()),
        };
        StatusLine::new(id)
            .slot()
            .tone(tone)
            .text(text)
            .theme(theme)
    }

    fn why(&self, theme: Theme, cx: &App) -> AnyElement {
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
            .child(if self.blocked {
                StatusLine::new("ok-why-note")
                    .slot()
                    .tone(Tone::Bad)
                    .text(m::offline_kit_desc_unavailable())
                    .theme(theme)
            } else {
                self.note("ok-why-note", "", theme, cx)
            })
            .into_any_element()
    }

    fn words(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let flow = self.flow.read(cx);
        let revealed = flow.is_revealed();
        let cover = (!revealed).then(|| {
            let reveal = self.flow.clone();
            Button::new("ok-reveal")
                .tonal()
                .icon(IconName::Eye)
                .label(m::offline_kit_words_reveal())
                .theme(theme)
                .on_click(move |_, window, cx| {
                    reveal.update(cx, |flow, cx| flow.reveal(window, cx));
                })
                .into_any_element()
        });
        let keep = |way: Way, icon: IconName, label: &'static str| {
            let keep = self.flow.clone();
            Button::new(("ok-keep", way as usize))
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .icon(if flow.is_kept(way) {
                    IconName::Check
                } else {
                    icon
                })
                .label(label)
                .disabled(!revealed)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    keep.update(cx, |flow, cx| flow.keep(way, window, cx));
                })
        };
        let (tone, text): (Tone, SharedString) = match flow.copy_error() {
            Some(error) => (Tone::Bad, error.clone()),
            None => (
                Tone::Hint,
                m::settings_ceremony_recovery_reveal_sub().into(),
            ),
        };
        pane()
            .child(Spans::new(&m::offline_kit_words_instruct()).text("ok-instruct", &theme))
            .child(words_panel(
                "ok-word",
                phrase::WORDS,
                flow.words(),
                cover,
                theme,
            ))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(keep(Way::Copy, IconName::Copy, m::common_copy()))
                    .child(keep(
                        Way::Pdf,
                        IconName::Download,
                        m::recovery_start_way_pdf(),
                    )),
            )
            .child(
                StatusLine::new("ok-words-note")
                    .slot()
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .into_any_element()
    }

    fn confirm(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let again = cx.weak_entity();
        let flow = self.flow.read(cx);
        let working = flow.is_working();
        pane()
            .child(div().child(Text::new(
                "ok-instruct-confirm".into(),
                m::offline_kit_words_confirm().into(),
            )))
            .child(quiz_rows(
                "ok-quiz",
                flow.quiz(),
                flow.answers(),
                flow.words(),
                working,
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
                        .disabled(working)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = again.update(cx, |this, cx| this.go(Step::Words, window, cx));
                        }),
                ),
            )
            .child(self.note("ok-confirm-note", "", theme, cx))
            .into_any_element()
    }

    fn file(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let choose = self.flow.clone();
        let retry = self.flow.clone();
        let flow = self.flow.read(cx);
        let (working, has_file) = (flow.is_working(), flow.has_file());
        let note = match (working, has_file) {
            (true, held) => StatusLine::new("ok-file-note")
                .slot()
                .tone(Tone::Busy)
                .text(if held {
                    m::offline_kit_file_checking()
                } else {
                    m::offline_kit_file_preparing()
                })
                .theme(theme),
            (false, true) => self.note("ok-file-note", m::offline_kit_file_hint(), theme, cx),
            (false, false) => self.note("ok-file-note", "", theme, cx),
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
                            .disabled(working || !has_file)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                choose.update(cx, |flow, cx| flow.choose(window, cx));
                            }),
                    )
                    .when(!working && !has_file, |el| {
                        el.child(
                            Button::new("ok-retry")
                                .variant(Variant::Neutral)
                                .label(m::common_retry())
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    retry.update(cx, |flow, cx| flow.load(cx));
                                }),
                        )
                    }),
            )
            .child(note)
            .into_any_element()
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> [Option<AnyElement>; 2] {
        let this = cx.weak_entity();
        let flow = self.flow.read(cx);
        let (working, has_file) = (flow.is_working(), flow.has_file());
        let act = self.flow.clone();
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
                .disabled(working)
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
                        .busy(working)
                        .busy_label(m::settings_ceremony_recovery_generating())
                        .on_click(move |_, _, cx| {
                            act.update(cx, |flow, cx| flow.prepare(cx));
                        })
                        .into_any_element(),
                ),
            ],
            Step::Words => [
                Some(back(Step::Why)),
                Some(
                    primary("ok-written", m::settings_ceremony_recovery_written_down())
                        .disabled(!flow.is_revealed())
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
                        .busy(working)
                        .busy_label(m::settings_ceremony_recovery_saving())
                        .disabled(!working && !flow.all_correct(cx))
                        .on_click(move |_, window, cx| {
                            act.update(cx, |flow, cx| flow.activate(window, cx));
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
                        .busy(working && has_file)
                        .busy_label(m::offline_kit_file_checking())
                        .disabled(!has_file)
                        .on_click(move |_, window, cx| {
                            act.update(cx, |flow, cx| flow.save(window, cx));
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

impl Render for RecoveryCeremony {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = match self.step {
            Step::Why => self.why(theme, cx),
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
            "recovery-ceremony",
            IconName::Support,
            m::settings_security_recovery_title(),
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
