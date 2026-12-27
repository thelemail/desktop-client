use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement, Render, Styled, Subscription, Task, Window,
    div,
};
use thelemail_core::api::billing;
use thelemail_core::register::checkout;
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthStep, Gate, HandoffCard};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::{Link, Status, Tone};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::zoom::px;

use super::parts;
use crate::settings::task;

const APP_HOST: &str = "Thelemail";

pub struct Choose {
    slot: u8,
    opened: bool,
    checking: bool,
    failed: bool,
    _check: Option<Task<()>>,
    _activation: Subscription,
    _watch: Subscription,
}

fn choose_url(origin: &str, slot: u8) -> String {
    format!("{}/u/{slot}/billing/choose", origin.trim_end_matches('/'))
}

fn host(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| {
            let host = u.host_str()?.to_owned();
            Some(match u.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        })
        .unwrap_or_else(|| origin.to_owned())
}

impl Choose {
    pub fn new(slot: u8, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.opened {
                this.check(cx);
            }
        });
        Self {
            slot,
            opened: false,
            checking: false,
            failed: false,
            _check: None,
            _activation: activation,
            _watch: super::watch(slot, cx),
        }
    }

    fn origin(cx: &Context<Self>) -> String {
        super::core(cx).net().config().web_origin.clone()
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let url = choose_url(&Self::origin(cx), self.slot);
        match thelemail_core::shell::open_external(&url) {
            Ok(()) => {
                self.opened = true;
                self.failed = false;
            }
            Err(err) => {
                tracing::warn!("billing: could not open plans: {err}");
                self.failed = true;
            }
        }
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.checking = true;
        self.failed = false;
        cx.notify();
        let core = super::core(cx);
        let slot = self.slot;
        self._check = Some(task::run(
            cx,
            async move {
                let sub = billing::subscription(core.api(), &id).await;
                if sub.as_ref().is_ok_and(checkout::paid) {
                    super::refresh(&core, &id).await;
                }
                sub
            },
            move |this, result, cx| {
                this.checking = false;
                match result {
                    Ok(sub) if checkout::paid(&sub) => super::inbox(slot, cx),
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!("billing: entitlement check failed: {err}");
                        this.failed = true;
                    }
                }
                cx.notify();
            },
        ));
    }

    fn done(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let tone = if self.failed { Tone::Bad } else { Tone::Hint };
        let text = if self.failed {
            m::billing_return_check_failed()
        } else {
            ""
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .child(
                Link::new("billing-choose-done", m::billing_choose_handoff_done())
                    .size(14.0)
                    .disabled(self.checking)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| this.check(cx)).ok();
                    }),
            )
            .child(
                Status::new("billing-choose-status")
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .into_any_element()
    }
}

impl Render for Choose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let card: AnyElement = if self.opened {
            HandoffCard::new(
                "billing-choose-handoff",
                m::billing_choose_handoff_title(),
                m::billing_choose_handoff_body(),
            )
            .route(APP_HOST, host(&Self::origin(cx)))
            .theme(theme)
            .on_retry(move |_, cx| {
                this.update(cx, |this, cx| this.open(cx)).ok();
            })
            .into_any_element()
        } else {
            AuthStep::new("billing-choose", m::billing_choose_handoff_title())
                .gate(Gate::Closed)
                .lede(m::billing_choose_handoff_body())
                .theme(theme)
                .child(
                    Button::new("billing-choose-open")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(m::billing_choose_handoff_open())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.open(cx)).ok();
                        }),
                )
                .into_any_element()
        };
        let done = self.done(theme, cx);
        parts::frame(theme, None, None, card, cx).child(done)
    }
}

#[cfg(test)]
mod tests {
    use super::{choose_url, host};

    #[test]
    fn plans_open_on_the_web_origin_for_the_same_slot() {
        assert_eq!(
            choose_url("https://app.thelemail.com/", 2),
            "https://app.thelemail.com/u/2/billing/choose"
        );
        assert_eq!(host("https://app.thelemail.com"), "app.thelemail.com");
        assert_eq!(host("http://localhost:5173"), "localhost:5173");
    }
}
