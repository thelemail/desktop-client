use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Text, Window, div,
};
use thelemail_core::api::billing::{self, PlanChange, PlanCode};
use thelemail_core::lifecycle::parse_ms;
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthCard, DoneMark};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{RadioGroup, RadioItem};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO};
use thelemail_ui::zoom::px;

use super::parts::{self, Badge, Sev, body};
use crate::router::LifecyclePage;
use crate::settings::task;

const REASONS: [&str; 6] = [
    "too_expensive",
    "not_using",
    "missing_feature",
    "switching",
    "break",
    "other",
];

fn reason_label(id: &str) -> &'static str {
    match id {
        "too_expensive" => m::lc_cancel_reason_too_expensive(),
        "not_using" => m::lc_cancel_reason_not_using(),
        "missing_feature" => m::lc_cancel_reason_missing_feature(),
        "switching" => m::lc_cancel_reason_switching(),
        "break" => m::lc_cancel_reason_break(),
        _ => m::lc_cancel_reason_other(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Survey,
    Offer,
    Confirm,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Cancel,
    Keep,
    Cheaper,
}

pub struct Cancellation {
    slot: u8,
    step: Step,
    reason: Option<&'static str>,
    clicks: u64,
    busy: bool,
    _task: Option<Task<()>>,
    _watch: Subscription,
}

impl Cancellation {
    pub fn new(slot: u8, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            slot,
            step: Step::Survey,
            reason: None,
            clicks: 0,
            busy: false,
            _task: None,
            _watch: super::watch(slot, cx),
        }
    }

    fn to(&mut self, step: Step, bump: bool, cx: &mut Context<Self>) {
        if bump {
            self.clicks += 1;
        }
        self.step = step;
        cx.notify();
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        let resume = action == Action::Keep
            && super::subscription(&id, cx).is_some_and(|s| s.cancel_at_period_end);
        self.busy = true;
        cx.notify();
        let core = super::core(cx);
        let slot = self.slot;
        self._task = Some(task::run_in(
            window,
            cx,
            async move {
                let result = match action {
                    Action::Cancel => billing::cancel(core.api(), &id).await.map(drop),
                    Action::Keep if resume => billing::resume(core.api(), &id).await.map(drop),
                    Action::Keep => Ok(()),
                    Action::Cheaper => billing::change_plan(
                        core.api(),
                        &id,
                        &PlanChange {
                            plan_code: &PlanCode::Personal,
                            interval: None,
                            seats: None,
                        },
                    )
                    .await
                    .map(drop),
                };
                if result.is_ok() {
                    super::refresh(&core, &id).await;
                }
                result
            },
            move |this, result, window, cx| {
                this.busy = false;
                match (action, result) {
                    (Action::Cancel, Ok(())) => this.to(Step::Done, true, cx),
                    (Action::Keep, Ok(())) => {
                        Toasts::push(window, cx, Toast::success(m::lc_cancel_plan_kept()));
                        super::inbox(slot, cx);
                    }
                    (Action::Cheaper, Ok(())) => {
                        Toasts::push(window, cx, Toast::success(m::lc_cancel_moved_personal()));
                        super::inbox(slot, cx);
                    }
                    (_, Err(err)) if super::declined(&err) => {}
                    (action, Err(err)) => {
                        tracing::warn!("lifecycle: cancellation step failed: {err}");
                        let text = match action {
                            Action::Cancel => m::lc_cancel_failed(),
                            Action::Keep => m::lc_cancel_update_failed(),
                            Action::Cheaper => m::lc_cancel_switch_failed(),
                        };
                        Toasts::push(window, cx, Toast::error(text));
                    }
                }
                cx.notify();
            },
        ));
    }

    fn back_button(&self, to: Option<Step>, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let slot = self.slot;
        Button::new("lc-cancel-back")
            .variant(Variant::Neutral)
            .size(Size::Lg)
            .icon(IconName::ArrowLeft)
            .accessibility_label(m::common_back())
            .theme(theme)
            .on_click(move |_, _, cx| match to {
                Some(step) => {
                    this.update(cx, |this, cx| this.to(step, false, cx)).ok();
                }
                None => super::inbox(slot, cx),
            })
            .into_any_element()
    }

    fn survey(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let pick = this.clone();
        let items = REASONS
            .iter()
            .map(|id| RadioItem::new(*id, reason_label(id)))
            .collect();
        let group = RadioGroup::new("lc-cancel-reasons", items)
            .value(self.reason)
            .theme(theme)
            .on_change(move |value, _, cx| {
                let found = REASONS.iter().copied().find(|r| *r == value.as_ref());
                pick.update(cx, |this, cx| {
                    this.reason = found;
                    cx.notify();
                })
                .ok();
            });
        AuthCard::new("lc-cancel-survey", m::lc_cancel_survey_title())
            .eyebrow(m::lc_cancel_eyebrow())
            .lede(m::lc_cancel_survey_intro())
            .theme(theme)
            .child(group)
            .child(parts::button_row(vec![
                self.back_button(None, theme, cx),
                div()
                    .flex_1()
                    .child(
                        Button::new("lc-cancel-continue")
                            .primary()
                            .size(Size::Lg)
                            .block()
                            .label(m::common_continue())
                            .trailing(IconName::ArrowRight)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| {
                                    let next = this.after_survey(cx);
                                    this.to(next, true, cx)
                                })
                                .ok();
                            }),
                    )
                    .into_any_element(),
            ]))
            .child(
                body(12.0, ColorToken::FgFaint, theme)
                    .text_center()
                    .child(parts::rich("legal", &m::lc_cancel_survey_legal(), theme)),
            )
            .into_any_element()
    }

    fn cheaper(&self, cx: &App) -> bool {
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        super::subscription(&id, cx)
            .and_then(|s| s.plan_code)
            .is_some_and(|code| {
                !matches!(
                    code,
                    PlanCode::Personal | PlanCode::Free | PlanCode::FreeFamily
                )
            })
    }

    fn after_survey(&self, cx: &App) -> Step {
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        if self.cheaper(cx) || super::can_move_to_free(&id, cx) {
            Step::Offer
        } else {
            Step::Confirm
        }
    }

    fn offer(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let free = super::can_move_to_free(&id, cx);
        let cheaper = self.cheaper(cx);
        let slot = self.slot;
        let accept = cx.weak_entity();
        let decline = cx.weak_entity();
        let mut buttons = Vec::new();
        if cheaper {
            buttons.push(
                Button::new("lc-cancel-cheaper")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::CircleArrowDown)
                    .label(m::lc_cancel_offer_accept())
                    .busy(self.busy)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        accept
                            .update(cx, |this, cx| this.act(Action::Cheaper, window, cx))
                            .ok();
                    })
                    .into_any_element(),
            );
        }
        if free {
            buttons.push(
                Button::new("lc-cancel-free")
                    .variant(if cheaper {
                        Variant::Tonal
                    } else {
                        Variant::Primary
                    })
                    .size(Size::Lg)
                    .block()
                    .label(m::lc_cancel_offer_free())
                    .theme(theme)
                    .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Downgrade, cx))
                    .into_any_element(),
            );
        }
        buttons.push(
            Button::new("lc-cancel-decline")
                .ghost()
                .size(Size::Lg)
                .block()
                .label(m::lc_cancel_offer_decline())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    decline
                        .update(cx, |this, cx| this.to(Step::Confirm, true, cx))
                        .ok();
                })
                .into_any_element(),
        );
        AuthCard::new("lc-cancel-offer", m::lc_cancel_offer_title())
            .eyebrow(m::lc_cancel_eyebrow())
            .theme(theme)
            .when(cheaper, |card| {
                card.child(parts::offer(
                    IconName::CircleArrowDown,
                    m::lc_cancel_offer_heading(),
                    m::lc_cancel_offer_body(),
                    theme,
                ))
            })
            .child(parts::actions(buttons))
            .into_any_element()
    }

    fn paid_through(&self, cx: &Context<Self>) -> String {
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let at = super::subscription(&id, cx)
            .and_then(|s| s.current_period_end)
            .and_then(|end| parse_ms(&end))
            .unwrap_or_else(super::now_ms);
        super::medium(at, &super::date_style(&id, cx))
    }

    fn confirm(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let paid = self.paid_through(cx);
        let this = cx.weak_entity();
        let line = |key: &'static str, date: String, text: AnyElement, first: bool| {
            div()
                .flex()
                .items_start()
                .gap(px(14.0))
                .py(px(12.0))
                .when(!first, |el| {
                    el.border_t_1()
                        .border_color(theme.color(ColorToken::Border))
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(128.0))
                        .font_family(FONT_MONO.name)
                        .text_size(px(12.5 * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::Pine700))
                        .child(Text::new(
                            ElementId::Name(format!("{key}-date").into()),
                            date.into(),
                        )),
                )
                .child(body(13.5, ColorToken::Fg, theme).flex_1().child(text))
        };
        AuthCard::new("lc-cancel-confirm", m::lc_cancel_confirm_title())
            .eyebrow(m::lc_cancel_eyebrow())
            .lede(m::lc_cancel_confirm_intro())
            .theme(theme)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(line(
                        "paid",
                        paid,
                        parts::rich("paid", &m::lc_cancel_confirm_paid(), theme),
                        true,
                    ))
                    .child(line(
                        "read-only",
                        m::lc_cancel_confirm_then_read_only().to_owned(),
                        parts::rich("read-only", &m::lc_cancel_confirm_read_only(), theme),
                        false,
                    ))
                    .child(line(
                        "kept",
                        m::lc_cancel_confirm_months_later().to_owned(),
                        parts::rich("kept", &m::lc_cancel_confirm_kept(), theme),
                        false,
                    )),
            )
            .child(parts::button_row(vec![
                self.back_button(
                    Some(match self.after_survey(cx) {
                        Step::Offer => Step::Offer,
                        _ => Step::Survey,
                    }),
                    theme,
                    cx,
                ),
                div()
                    .flex_1()
                    .child(
                        Button::new("lc-cancel-submit")
                            .variant(Variant::DangerSolid)
                            .size(Size::Lg)
                            .block()
                            .icon(IconName::CircleXmark)
                            .label(m::lc_cancel_confirm_submit())
                            .busy(self.busy)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.act(Action::Cancel, window, cx))
                                    .ok();
                            }),
                    )
                    .into_any_element(),
            ]))
            .child(parts::legal(m::lc_cancel_confirm_legal(), theme))
            .into_any_element()
    }

    fn done(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let slot = self.slot;
        let id = super::account_id(slot, cx).unwrap_or_default();
        let email = super::profile(&id, cx)
            .map(|me| me.email)
            .unwrap_or_default();
        let paid = self.paid_through(cx);
        let this = cx.weak_entity();
        AuthCard::new("lc-cancel-done", m::lc_cancel_done_title())
            .lede_content(parts::rich("lede", &m::lc_cancel_done_paid(&paid), theme))
            .theme(theme)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .child(DoneMark::new("lc-cancel-mark").theme(theme)),
            )
            .child(parts::confirmed(
                IconName::EnvelopeCircleCheck,
                parts::rich("email", &m::lc_cancel_done_email(&email), theme),
                theme,
            ))
            .child(parts::actions(vec![
                Button::new("lc-cancel-inbox")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::ArrowLeft)
                    .label(m::lc_back_to_your_mailbox())
                    .theme(theme)
                    .on_click(move |_, _, cx| super::inbox(slot, cx))
                    .into_any_element(),
                Button::new("lc-cancel-keep")
                    .ghost()
                    .size(Size::Lg)
                    .block()
                    .label(m::lc_cancel_done_keep())
                    .busy(self.busy)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.act(Action::Keep, window, cx))
                            .ok();
                    })
                    .into_any_element(),
            ]))
            .child(parts::legal(m::lc_cancel_done_clicks(self.clicks), theme))
            .into_any_element()
    }
}

impl Render for Cancellation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let card = match self.step {
            Step::Survey => self.survey(theme, cx),
            Step::Offer => self.offer(theme, cx),
            Step::Confirm => self.confirm(theme, cx),
            Step::Done => self.done(theme, cx),
        };
        parts::frame(
            theme,
            Some(Badge {
                label: m::billing_cancel_badge(),
                sev: Sev::Plain,
            }),
            Some(self.slot),
            card,
            cx,
        )
    }
}
