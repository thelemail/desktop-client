use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, IntoElement, ParentElement, Render, Styled, Subscription, Task, Text, Window, div,
};
use thelemail_core::api::deletion;
use thelemail_core::lifecycle::{days_left, parse_ms};
use thelemail_i18n::dates::format_date_spelled;
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthStep, Gate};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::Note;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;

use super::parts::{self, body};
use crate::settings::task;

pub struct DeletionPending {
    slot: u8,
    busy: bool,
    failed: bool,
    signing_out: bool,
    _task: Option<Task<()>>,
    _watch: Subscription,
}

impl DeletionPending {
    pub fn new(slot: u8, cx: &mut Context<Self>) -> Self {
        Self {
            slot,
            busy: false,
            failed: false,
            signing_out: false,
            _task: None,
            _watch: super::watch(slot, cx),
        }
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.busy = true;
        self.failed = false;
        cx.notify();
        let core = super::core(cx);
        let slot = self.slot;
        self._task = Some(task::run(
            cx,
            async move {
                deletion::cancel(core.api(), &id).await?;
                thelemail_core::account::load_profile(&core, &id).await;
                Ok::<_, thelemail_core::api::ApiError>(())
            },
            move |this, result, cx| match result {
                Ok(()) => super::inbox(slot, cx),
                Err(err) => {
                    if !super::declined(&err) {
                        tracing::warn!("lifecycle: keeping the account failed: {err}");
                        this.failed = true;
                    }
                    this.busy = false;
                    cx.notify();
                }
            },
        ));
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        if self.signing_out {
            return;
        }
        self.signing_out = true;
        cx.notify();
        let gate = crate::gate::gate(cx);
        gate.update(cx, |gate, cx| gate.sign_out(cx));
    }
}

impl Render for DeletionPending {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let style = super::date_style(&id, cx);
        let scheduled = super::profile(&id, cx).and_then(|me| me.deletion);
        let (requested, purge, left) = scheduled
            .as_ref()
            .map(|d| {
                let requested = parse_ms(&d.requested_at);
                let purge = parse_ms(&d.purge_at);
                (
                    requested
                        .map(|ms| format_date_spelled(ms, &style))
                        .unwrap_or_default(),
                    purge
                        .map(|ms| format_date_spelled(ms, &style))
                        .unwrap_or_default(),
                    purge.map(|ms| days_left(ms, super::now_ms())).unwrap_or(0),
                )
            })
            .unwrap_or_default();
        let lede = if left > 0 {
            m::lc_deletion_body_days(left as u64, &requested, &purge)
        } else {
            m::lc_deletion_body(&requested, &purge)
        };
        let busy = self.busy || self.signing_out;
        let keep = cx.weak_entity();
        let out = cx.weak_entity();
        let card = AuthStep::new("lc-deletion", m::lc_deletion_title())
            .gate(Gate::Ajar)
            .lede_content(parts::rich("lede", &lede, theme))
            .theme(theme)
            .child(
                div().flex().justify_center().child(
                    Icon::hidden(IconName::CalendarClock)
                        .size(24.0)
                        .color(theme.color(ColorToken::FgMuted)),
                ),
            )
            .child(
                body(14.0, ColorToken::FgMuted, theme)
                    .text_center()
                    .child(Text::new(
                        "deactivated".into(),
                        m::lc_deletion_deactivated().into(),
                    )),
            )
            .when(self.failed, |card| {
                card.child(
                    Note::error("lc-deletion-failed")
                        .theme(theme)
                        .child(Text::new(
                            "text".into(),
                            m::lc_deletion_cancel_failed().into(),
                        )),
                )
            })
            .child(parts::actions(vec![
                Button::new("lc-deletion-keep")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::Undo)
                    .label(m::lc_deletion_keep())
                    .busy(self.busy)
                    .busy_label(m::lc_deletion_restoring())
                    .disabled(busy)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        keep.update(cx, |this, cx| this.keep(cx)).ok();
                    })
                    .into_any_element(),
                Button::new("lc-deletion-sign-out")
                    .variant(Variant::Neutral)
                    .size(Size::Lg)
                    .block()
                    .icon(IconName::SignOut)
                    .label(m::lc_deletion_sign_out())
                    .disabled(busy)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        out.update(cx, |this, cx| this.sign_out(cx)).ok();
                    })
                    .into_any_element(),
            ]));
        parts::frame(theme, None, None, card, cx)
    }
}
