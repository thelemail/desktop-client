use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Text, Window, div,
    relative,
};
use thelemail_core::account::plans::{format_bytes, store_step};
use thelemail_core::api::billing;
use thelemail_core::lifecycle::{
    self, Finding, Preview, Severity, can_confirm, format_day, groups, ineligible_message,
    store_cancel_required, target_plan_name,
};
use thelemail_core::register::plans::tier_name;
use thelemail_i18n::{DateStyle, m};
use thelemail_ui::auth::{AuthCard, DoneMark};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::Note;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_PILL, RADIUS_SM};
use thelemail_ui::zoom::px;

use super::parts::{self, Badge, Sev, body};
use crate::settings::task;

enum State {
    Loading,
    Failed,
    Ready(Preview),
    Done(Option<Preview>),
}

pub struct Downgrade {
    slot: u8,
    state: State,
    busy: bool,
    notice: Option<&'static str>,
    rest_open: bool,
    _task: Option<Task<()>>,
    _load: Option<Task<()>>,
    _watch: Subscription,
}

impl Downgrade {
    pub fn new(slot: u8, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            slot,
            state: State::Loading,
            busy: false,
            notice: None,
            rest_open: false,
            _task: None,
            _load: None,
            _watch: super::watch(slot, cx),
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(id) = super::account_id(self.slot, cx) else {
            self.state = State::Failed;
            return;
        };
        if matches!(self.state, State::Failed) {
            self.state = State::Loading;
            cx.notify();
        }
        let core = super::core(cx);
        self._load = Some(task::run(
            cx,
            async move { billing::downgrade_preview(core.api(), &id).await },
            |this, result, cx| {
                match result {
                    Ok(raw) => {
                        this.state = State::Ready(lifecycle::parse_preview(&raw));
                    }
                    Err(err) => {
                        tracing::warn!("lifecycle: downgrade preview failed: {err}");
                        this.state = State::Failed;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        self.change(true, cx);
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        self.change(false, cx);
    }

    fn change(&mut self, schedule: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.busy = true;
        self.notice = None;
        cx.notify();
        let core = super::core(cx);
        self._task = Some(task::run(
            cx,
            async move {
                let result = if schedule {
                    billing::request_downgrade(core.api(), &id).await
                } else {
                    billing::cancel_downgrade(core.api(), &id).await
                };
                if result.is_ok() {
                    super::refresh(&core, &id).await;
                }
                result
            },
            move |this, result, cx| {
                this.busy = false;
                match (result, schedule) {
                    (Ok(_), true) => {
                        let shown = match std::mem::replace(&mut this.state, State::Loading) {
                            State::Ready(preview) => Some(preview),
                            State::Done(preview) => preview,
                            _ => None,
                        };
                        this.state = State::Done(shown);
                    }
                    (Ok(_), false) => {
                        this.state = State::Loading;
                        this.load(cx);
                    }
                    (Err(err), _) if super::declined(&err) => {}
                    (Err(err), _) => {
                        tracing::warn!("lifecycle: downgrade change failed: {err}");
                        this.notice = Some(if schedule {
                            m::lc_downgrade_schedule_failed()
                        } else {
                            m::lc_downgrade_undo_failed()
                        });
                    }
                }
                cx.notify();
            },
        ));
    }
}

fn severity_tint(severity: Severity) -> ColorToken {
    match severity {
        Severity::Blocker => ColorToken::Danger500,
        Severity::Stops => ColorToken::Warning500,
        Severity::Warn => ColorToken::Brass500,
        Severity::Unaffected => ColorToken::Success700,
    }
}

fn finding_row(
    index: usize,
    finding: &Finding,
    preview: &Preview,
    detail: bool,
    theme: Theme,
) -> AnyElement {
    let quota = preview.storage_bytes_per_mailbox.filter(|q| *q > 0);
    let first = finding.mailboxes.as_ref().and_then(|b| b.first());
    let meter = match (detail, first, quota) {
        (true, Some(boxed), Some(quota)) => {
            let used = (boxed.bytes_used as f32 / quota as f32).min(1.0);
            Some(
                div()
                    .h(px(6.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(theme.color(ColorToken::Border))
                    .child(
                        div()
                            .h_full()
                            .w(relative(used))
                            .rounded(px(RADIUS_PILL))
                            .bg(theme.color(ColorToken::Warning500)),
                    )
                    .into_any_element(),
            )
        }
        _ => None,
    };
    let addresses: Vec<String> = if detail {
        let mut out: Vec<String> = finding
            .domains
            .iter()
            .flatten()
            .flat_map(|d| d.addresses.iter().cloned())
            .collect();
        if let Some(boxes) = finding.mailboxes.as_ref().filter(|b| b.len() > 1) {
            out.extend(
                boxes
                    .iter()
                    .map(|b| m::lc_impact_mailbox_over(&b.email, format_bytes(b.bytes_over))),
            );
        }
        out
    } else {
        Vec::new()
    };
    div()
        .id(("finding", index))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme.color(ColorToken::Border))
        .child(
            body(13.5, ColorToken::FgStrong, theme)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Text::new("title".into(), finding.title.clone().into())),
        )
        .child(
            body(13.0, ColorToken::FgMuted, theme)
                .child(Text::new("summary".into(), finding.summary.clone().into())),
        )
        .children(meter)
        .when(!addresses.is_empty(), |el| {
            el.child(div().flex().flex_col().gap(px(2.0)).pl(px(10.0)).children(
                addresses.into_iter().enumerate().map(|(i, line)| {
                    div()
                        .font_family(FONT_MONO.name)
                        .text_size(px(12.0 * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::Fg))
                        .child(Text::new(("address", i).into(), line.into()))
                }),
            ))
        })
        .into_any_element()
}

fn impact(
    preview: &Preview,
    open: bool,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Downgrade>,
) -> AnyElement {
    let all = groups(preview);
    let changed = all.iter().filter(|g| g.severity != Severity::Unaffected);
    let rest = all.iter().find(|g| g.severity == Severity::Unaffected);
    let this = cx.weak_entity();
    let focus = window
        .use_keyed_state("lc-impact-rest-focus", cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
    let ring = theme.color(ColorToken::FocusRing);
    div()
        .id("lc-impact")
        .flex()
        .flex_col()
        .gap(px(14.0))
        .children(changed.enumerate().map(|(gi, group)| {
            div()
                .id(("group", gi))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .pb(px(6.0))
                        .child(
                            div()
                                .size(px(8.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(theme.color(severity_tint(group.severity))),
                        )
                        .child(
                            body(13.0, ColorToken::FgStrong, theme)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(Text::new("heading".into(), group.heading.clone().into())),
                        ),
                )
                .children(
                    group
                        .findings
                        .iter()
                        .enumerate()
                        .map(|(i, f)| finding_row(i, f, preview, true, theme)),
                )
        }))
        .children(rest.map(|group| {
            div()
                .id("rest")
                .flex()
                .flex_col()
                .child(
                    div()
                        .id("lc-impact-rest")
                        .role(Role::Button)
                        .aria_expanded(open)
                        .aria_label(SharedString::from(group.heading.clone()))
                        .track_focus(&focus.tab_index(0))
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .rounded(px(RADIUS_SM))
                        .cursor_pointer()
                        .when(keyboard, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(-3.0))
                                    .left(px(-3.0))
                                    .right(px(-3.0))
                                    .bottom(px(-3.0))
                                    .rounded(px(RADIUS_SM + 3.0))
                                    .border(px(2.0))
                                    .border_color(ring),
                            )
                        })
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                this.rest_open = !this.rest_open;
                                cx.notify();
                            })
                            .ok();
                        })
                        .child(
                            Icon::hidden(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size(12.0)
                            .color(theme.color(ColorToken::FgMuted)),
                        )
                        .child(body(13.0, ColorToken::FgMuted, theme).child(group.heading.clone())),
                )
                .when(open, |el| {
                    el.children(
                        group
                            .findings
                            .iter()
                            .enumerate()
                            .map(|(i, f)| finding_row(i, f, preview, false, theme)),
                    )
                })
        }))
        .into_any_element()
}

fn back(slot: u8, theme: Theme) -> AnyElement {
    Button::new("lc-downgrade-inbox")
        .primary()
        .size(Size::Lg)
        .block()
        .label(m::lc_back_to_your_mailbox())
        .theme(theme)
        .on_click(move |_, _, cx| super::inbox(slot, cx))
        .into_any_element()
}

impl Downgrade {
    #[allow(clippy::too_many_arguments)]
    fn ready(
        &self,
        preview: &Preview,
        plan: &str,
        effective: Option<String>,
        workspace: &str,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let slot = self.slot;
        if let Some(reason) = ineligible_message(Some(preview), workspace) {
            return AuthCard::new(
                "lc-downgrade-ineligible",
                m::lc_downgrade_plan_for(workspace),
            )
            .eyebrow(m::lc_downgrade_plan_eyebrow())
            .lede(reason)
            .theme(theme)
            .when(!preview.findings.is_empty(), |card| {
                card.child(impact(preview, self.rest_open, theme, window, cx))
            })
            .child(back(slot, theme))
            .into_any_element();
        }
        let target = target_plan_name(Some(preview));
        let id = super::account_id(slot, cx).unwrap_or_default();
        let store = super::subscription(&id, cx)
            .as_ref()
            .and_then(store_step)
            .filter(|_| store_cancel_required(Some(preview)));
        let intro = match &effective {
            Some(date) => m::lc_downgrade_intro_on(date, plan),
            None => m::lc_downgrade_intro_period_end(plan),
        };
        let sub = match &effective {
            Some(date) => m::lc_downgrade_effective_on(date),
            None => m::lc_downgrade_effective_period_end().to_owned(),
        };
        let confirm_label = match &effective {
            Some(date) => m::lc_downgrade_confirm_on(target, date),
            None => m::lc_downgrade_confirm(target),
        };
        let this = cx.weak_entity();
        let store_block = store.map(|store| {
            let url = store.url.clone();
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    body(13.0, ColorToken::Fg, theme).child(Text::new(
                        "store-turn-off".into(),
                        format!(
                            "1. {}",
                            m::lc_downgrade_store_step_turn_off(store.label, plan)
                        )
                        .into(),
                    )),
                )
                .child(body(13.0, ColorToken::Fg, theme).child(Text::new(
                    "store-confirm".into(),
                    format!("2. {}", m::lc_downgrade_store_step_confirm(store.label)).into(),
                )))
                .child(
                    Button::new("lc-downgrade-store")
                        .variant(Variant::Neutral)
                        .size(Size::Lg)
                        .block()
                        .icon(IconName::ArrowUpRightFromSquare)
                        .label(m::lc_downgrade_store_open(store.label))
                        .theme(theme)
                        .on_click(move |_, _, _| {
                            if let Err(err) = thelemail_core::shell::open_external(&url) {
                                tracing::warn!("lifecycle: could not open store: {err}");
                            }
                        }),
                )
        });
        let actions = parts::button_row(vec![
            Button::new("lc-downgrade-back")
                .variant(Variant::Neutral)
                .size(Size::Lg)
                .icon(IconName::ArrowLeft)
                .accessibility_label(m::common_back())
                .theme(theme)
                .on_click(move |_, _, cx| super::inbox(slot, cx))
                .into_any_element(),
            div()
                .flex_1()
                .child(
                    Button::new("lc-downgrade-confirm")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(confirm_label)
                        .busy(self.busy)
                        .disabled(!can_confirm(Some(preview)))
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.confirm(cx)).ok();
                        }),
                )
                .into_any_element(),
        ]);
        AuthCard::new("lc-downgrade", m::lc_downgrade_title())
            .eyebrow(m::lc_downgrade_eyebrow())
            .lede(intro)
            .theme(theme)
            .child(parts::summary(
                "summary",
                IconName::CircleArrowDown,
                m::lc_downgrade_from_to(plan, target),
                sub,
                Some(parts::price("€0", theme)),
                theme,
            ))
            .child(impact(preview, self.rest_open, theme, window, cx))
            .children(store_block)
            .child(parts::offer(
                IconName::CircleArrowDown,
                m::lc_downgrade_staying_title(plan),
                m::lc_downgrade_staying_body(),
                theme,
            ))
            .child(actions)
            .when(preview.blocked, |card| {
                card.child(parts::lock_note(m::lc_downgrade_blocked(), theme))
            })
            .when_some(self.notice, |card, notice| {
                card.child(
                    Note::error("lc-downgrade-notice")
                        .theme(theme)
                        .child(Text::new("text".into(), notice.into())),
                )
            })
            .child(parts::legal(m::lc_downgrade_legal(plan), theme))
            .into_any_element()
    }

    fn done(
        &self,
        preview: Option<&Preview>,
        plan: &str,
        effective: Option<String>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let target = target_plan_name(preview);
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let email = super::profile(&id, cx)
            .map(|me| me.email)
            .unwrap_or_else(|| m::lc_downgrade_your_mailbox().to_owned());
        let lede = match &effective {
            Some(date) => m::lc_downgrade_done_on(date, target),
            None => m::lc_downgrade_done_period_end(target),
        };
        let this = cx.weak_entity();
        AuthCard::new("lc-downgrade-done", m::lc_downgrade_done_title())
            .eyebrow(m::lc_downgrade_eyebrow())
            .lede(lede)
            .theme(theme)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .child(DoneMark::new("lc-downgrade-mark").theme(theme)),
            )
            .child(parts::confirmed(
                IconName::EnvelopeCircleCheck,
                Text::new("email".into(), m::lc_downgrade_done_email(&email).into())
                    .into_any_element(),
                theme,
            ))
            .child(parts::actions(vec![
                back(self.slot, theme),
                Button::new("lc-downgrade-keep")
                    .ghost()
                    .size(Size::Lg)
                    .block()
                    .label(m::lc_downgrade_keep(plan))
                    .busy(self.busy)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.keep(cx)).ok();
                    })
                    .into_any_element(),
            ]))
            .when_some(self.notice, |card, notice| {
                card.child(
                    Note::error("lc-downgrade-notice")
                        .theme(theme)
                        .child(Text::new("text".into(), notice.into())),
                )
            })
            .into_any_element()
    }
}

fn effective(
    preview: Option<&Preview>,
    period_end: Option<&str>,
    style: &DateStyle,
) -> Option<String> {
    format_day(
        preview
            .and_then(|p| p.effective_at.as_deref())
            .or(period_end),
        style,
    )
}

impl Render for Downgrade {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let slot = self.slot;
        let id = super::account_id(slot, cx).unwrap_or_default();
        let sub = super::subscription(&id, cx);
        let style = super::date_style(&id, cx);
        let plan = sub
            .as_ref()
            .and_then(|s| s.plan_code.as_ref())
            .map(tier_name)
            .unwrap_or_else(|| m::lc_downgrade_your_plan());
        let workspace = super::membership(&id, cx)
            .map(|ms| ms.workspace.name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| m::lc_downgrade_this_workspace().to_owned());
        let period_end = sub.as_ref().and_then(|s| s.current_period_end.clone());
        let card = match &self.state {
            State::Loading => {
                AuthCard::new("lc-downgrade-loading", m::lc_downgrade_loading_title())
                    .eyebrow(m::lc_downgrade_eyebrow())
                    .theme(theme)
                    .child(
                        LoadState::loading("lc-downgrade-wait", m::common_loading()).theme(theme),
                    )
                    .into_any_element()
            }
            State::Failed => {
                let this = cx.weak_entity();
                AuthCard::new("lc-downgrade-error", m::lc_downgrade_load_error_title())
                    .eyebrow(m::lc_downgrade_eyebrow())
                    .theme(theme)
                    .child(
                        LoadState::error("lc-downgrade-failed", m::lc_downgrade_load_failed())
                            .on_retry(move |_, _, cx| {
                                this.update(cx, |this, cx| this.load(cx)).ok();
                            })
                            .theme(theme),
                    )
                    .child(back(slot, theme))
                    .into_any_element()
            }
            State::Ready(preview) => {
                let preview = preview.clone();
                let when = effective(Some(&preview), period_end.as_deref(), &style);
                self.ready(&preview, plan, when, &workspace, theme, window, cx)
            }
            State::Done(preview) => {
                let preview = preview.clone();
                let when = effective(preview.as_ref(), period_end.as_deref(), &style);
                self.done(preview.as_ref(), plan, when, theme, cx)
            }
        };
        parts::frame(
            theme,
            Some(Badge {
                label: m::lc_badge_change_plan(),
                sev: Sev::Warn,
            }),
            Some(slot),
            card,
            cx,
        )
    }
}
