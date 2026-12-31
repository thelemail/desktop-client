use std::time::Instant;

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::recovery::phrase;
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthStep, StepPills, link_row};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Fine, Link, Status, Tone};
use thelemail_ui::icons::IconName;
use thelemail_ui::state::Delayed;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::zoom::px;

use crate::kit_flow::{FlowEvent, KitFlow, Way};
use crate::nav::navigator;
use crate::router::{Route, resolve_return_to};
use crate::secure;
use crate::services::Services;
use crate::settings::security::phrase::{quiz_rows, words_panel};

const STEPS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Words,
    Confirm,
    File,
    Blocked,
}

pub struct RecoveryPage {
    slot: u8,
    account_id: String,
    return_to: Route,
    flow: Entity<KitFlow>,
    step: Step,
    indicator: Delayed,
    _tick: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl RecoveryPage {
    pub fn new(
        slot: u8,
        redirect: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let record = cx.global::<Services>().core().accounts().by_slot(slot);
        let (account_id, email) = record.map(|r| (r.account_id, r.email)).unwrap_or_default();
        let flow = cx.new(|cx| KitFlow::new(account_id.clone(), email, window, cx));
        let subscriptions = vec![
            cx.observe_in(&flow, window, |this, _, window, cx| {
                this.tick(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&flow, window, |this, flow, event, window, cx| {
                match event {
                    FlowEvent::Prepared if this.step == Step::Blocked => this.step = Step::Words,
                    FlowEvent::Prepared => {}
                    FlowEvent::Blocked => this.step = Step::Blocked,
                    FlowEvent::Submitted => {
                        if this.step == Step::Confirm {
                            flow.update(cx, |flow, cx| flow.activate(window, cx));
                        }
                    }
                    FlowEvent::Activated => {
                        this.step = Step::File;
                        flow.update(cx, |flow, cx| flow.load(cx));
                    }
                    FlowEvent::Checked => {}
                }
                cx.notify();
            }),
        ];
        let mut page = Self {
            slot,
            account_id,
            return_to: resolve_return_to(redirect.as_deref(), slot),
            flow,
            step: Step::Words,
            indicator: Delayed::new(),
            _tick: None,
            _subscriptions: subscriptions,
        };
        page.flow.update(cx, |flow, cx| flow.prepare(cx));
        page.tick(window, cx);
        page
    }

    pub fn is_for(&self, slot: u8, redirect: &Option<String>) -> bool {
        self.slot == slot && self.return_to == resolve_return_to(redirect.as_deref(), slot)
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let flow = self.flow.read(cx);
        let active = self.step == Step::Words && flow.words().is_none() && flow.error().is_none();
        let Some(at) = self.indicator.update(active, (), Instant::now()) else {
            self._tick = None;
            return;
        };
        let wait = at.saturating_duration_since(Instant::now());
        self._tick = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tick(window, cx);
                cx.notify();
            });
        }));
    }

    fn show(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        self.flow.update(cx, |flow, cx| {
            flow.clear_error(cx);
            if step == Step::Confirm {
                flow.focus_quiz(window, cx);
            }
        });
        cx.notify();
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if self.step == Step::Blocked {
            cx.global::<Services>()
                .core()
                .accounts()
                .defer_recovery(&self.account_id);
        }
        self.flow.read(cx).settle(cx);
        let route = self.return_to.clone();
        navigator(cx).update(cx, |nav, cx| nav.reset(route, cx));
    }

    fn words(&self, theme: Theme, cx: &mut Context<Self>) -> AuthStep {
        let flow = self.flow.read(cx);
        let revealed = flow.is_revealed();
        let cover = (!revealed).then(|| self.cover(theme, cx));
        let mut ways = vec![
            (Way::Pdf, IconName::Download, m::recovery_start_way_pdf()),
            (Way::Copy, IconName::Copy, m::recovery_start_way_copy()),
        ];
        if secure::CAN_PRINT {
            ways.push((Way::Print, IconName::Print, m::recovery_start_way_print()));
        }
        let ways = ways.into_iter().map(|(way, icon, label)| {
            let keep = self.flow.clone();
            Button::new(("recovery-way", way as usize))
                .variant(Variant::Outline)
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
        });
        let (tone, text): (Tone, SharedString) = match flow.copy_error() {
            Some(error) => (Tone::Bad, error.clone()),
            None => (Tone::Hint, m::recovery_start_phrase_note().into()),
        };
        let next = cx.weak_entity();
        AuthStep::new("recovery-words", m::recovery_start_title())
            .lede(m::auth_s_recovery_sentence())
            .compact()
            .pills(StepPills::new("recovery-pills", STEPS, 0).theme(theme))
            .child(words_panel(
                "recovery-word",
                phrase::WORDS,
                flow.words(),
                cover,
                theme,
            ))
            .child(div().flex().flex_wrap().gap(px(8.0)).children(ways))
            .child(
                Status::new("recovery-words-status")
                    .slot()
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .child(
                primary("recovery-continue", m::common_continue(), theme)
                    .disabled(!revealed)
                    .on_click(move |_, window, cx| {
                        next.update(cx, |this, cx| this.show(Step::Confirm, window, cx))
                            .ok();
                    }),
            )
            .child(Fine::new().theme(theme).child(Text::new(
                "footer".into(),
                m::recovery_start_footer().into(),
            )))
    }

    fn cover(&self, theme: Theme, cx: &App) -> AnyElement {
        let flow = self.flow.read(cx);
        let act = self.flow.clone();
        if flow.words().is_some() {
            return Button::new("recovery-reveal")
                .tonal()
                .size(Size::Lg)
                .icon(IconName::Eye)
                .label(m::settings_ceremony_recovery_reveal())
                .theme(theme)
                .on_click(move |_, window, cx| {
                    act.update(cx, |flow, cx| flow.reveal(window, cx));
                })
                .into_any_element();
        }
        if let Some(error) = flow.error() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(10.0))
                .w_full()
                .px(px(24.0))
                .child(
                    Status::new("recovery-generate-error")
                        .tone(Tone::Bad)
                        .text(error.clone())
                        .theme(theme),
                )
                .child(
                    Button::new("recovery-retry")
                        .icon(IconName::Redo)
                        .label(m::recovery_start_retry())
                        .theme(theme)
                        .on_click(move |_, _, cx| act.update(cx, |flow, cx| flow.prepare(cx))),
                )
                .into_any_element();
        }
        if self.indicator.visible() {
            return Status::new("recovery-generating")
                .tone(Tone::Busy)
                .text(m::settings_ceremony_recovery_generating())
                .theme(theme)
                .into_any_element();
        }
        div().into_any_element()
    }

    fn confirm(&self, theme: Theme, cx: &mut Context<Self>) -> AuthStep {
        let flow = self.flow.read(cx);
        let working = flow.is_working();
        let submit = self.flow.clone();
        let again = cx.weak_entity();
        AuthStep::new("recovery-confirm", m::recovery_start_confirm_title())
            .lede(m::offline_kit_words_confirm())
            .pills(StepPills::new("recovery-pills", STEPS, 1).theme(theme))
            .child(quiz_rows(
                "recovery-quiz",
                flow.quiz(),
                flow.answers(),
                flow.words(),
                working,
                theme,
                cx,
            ))
            .child(
                Status::new("recovery-confirm-status")
                    .slot()
                    .tone(Tone::Bad)
                    .text(flow.error().cloned().unwrap_or_default())
                    .theme(theme),
            )
            .child(
                primary("recovery-activate", m::common_continue(), theme)
                    .busy(working)
                    .busy_label(m::settings_ceremony_recovery_saving())
                    .disabled(!working && !flow.all_correct(cx))
                    .on_click(move |_, window, cx| {
                        submit.update(cx, |flow, cx| flow.activate(window, cx));
                    }),
            )
            .child(
                link_row(&theme).child(
                    Link::new("recovery-words-again", m::offline_kit_words_again())
                        .muted()
                        .disabled(working)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            again
                                .update(cx, |this, cx| this.show(Step::Words, window, cx))
                                .ok();
                        }),
                ),
            )
    }

    fn file(&self, theme: Theme, cx: &mut Context<Self>) -> AuthStep {
        let flow = self.flow.read(cx);
        let (working, checked, has_file) = (flow.is_working(), flow.is_checked(), flow.has_file());
        let (tone, text): (Tone, SharedString) = match flow.error() {
            Some(error) => (Tone::Bad, error.clone()),
            None if checked => (Tone::Ok, m::offline_kit_done_title().into()),
            None => (Tone::Hint, SharedString::default()),
        };
        let label = if checked {
            m::common_continue()
        } else if has_file {
            m::offline_kit_file_save()
        } else {
            m::recovery_start_retry()
        };
        let act = cx.weak_entity();
        let later = cx.weak_entity();
        let choose = self.flow.clone();
        let mut links = link_row(&theme);
        if has_file && !checked {
            links = links.child(
                Link::new("recovery-file-choose", m::offline_kit_file_choose())
                    .muted()
                    .disabled(working)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        choose.update(cx, |flow, cx| flow.choose(window, cx));
                    }),
            );
        }
        if !checked {
            links = links.child(
                Link::new("recovery-file-later", m::recovery_start_file_later())
                    .muted()
                    .disabled(working)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        later.update(cx, |this, cx| this.open(cx)).ok();
                    }),
            );
        }
        AuthStep::new("recovery-file", m::recovery_start_file_title())
            .lede(m::recovery_start_file_lede())
            .pills(StepPills::new("recovery-pills", STEPS, 2).theme(theme))
            .child(
                Status::new("recovery-file-status")
                    .slot()
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .child(
                primary("recovery-file-act", label, theme)
                    .busy(working)
                    .busy_label(if has_file {
                        m::offline_kit_file_checking()
                    } else {
                        m::offline_kit_file_preparing()
                    })
                    .on_click(move |_, window, cx| {
                        act.update(cx, |this, cx| {
                            if checked {
                                this.open(cx);
                            } else {
                                this.flow.update(cx, |flow, cx| {
                                    if has_file {
                                        flow.save(window, cx);
                                    } else {
                                        flow.load(cx);
                                    }
                                });
                            }
                        })
                        .ok();
                    }),
            )
            .child(links)
    }

    fn blocked(&self, theme: Theme, cx: &mut Context<Self>) -> AuthStep {
        let flow = self.flow.read(cx);
        let working = flow.is_working();
        let open = cx.weak_entity();
        let retry = self.flow.clone();
        AuthStep::new("recovery-blocked", m::desktop_recovery_blocked_title())
            .lede(m::desktop_recovery_blocked_lede())
            .child(
                Status::new("recovery-blocked-status")
                    .slot()
                    .tone(Tone::Bad)
                    .text(flow.error().cloned().unwrap_or_default())
                    .theme(theme),
            )
            .child(
                primary("recovery-blocked-open", m::common_continue(), theme).on_click(
                    move |_, _, cx| {
                        open.update(cx, |this, cx| this.open(cx)).ok();
                    },
                ),
            )
            .child(
                link_row(&theme).child(
                    Link::new("recovery-blocked-retry", m::recovery_start_retry())
                        .muted()
                        .disabled(working)
                        .theme(theme)
                        .on_click(move |_, _, cx| retry.update(cx, |flow, cx| flow.prepare(cx))),
                ),
            )
    }
}

fn primary(id: &'static str, label: &'static str, theme: Theme) -> Button {
    Button::new(id)
        .primary()
        .size(Size::Lg)
        .block()
        .label(label)
        .theme(theme)
}

impl Render for RecoveryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let card = match self.step {
            Step::Words => self.words(theme, cx),
            Step::Confirm => self.confirm(theme, cx),
            Step::File => self.file(theme, cx),
            Step::Blocked => self.blocked(theme, cx),
        };
        crate::auth_shell::bare(theme, cx).child(card.theme(theme))
    }
}

pub fn new(
    slot: u8,
    redirect: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<RecoveryPage> {
    cx.new(|cx| RecoveryPage::new(slot, redirect, window, cx))
}
