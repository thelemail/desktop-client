use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, IntoElement, ParentElement, Render, Styled, Task, Text,
    Window, div,
};
use thelemail_core::api::lifecycle as api;
use thelemail_core::guard::Stage;
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthStep, Gate};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::parts::{self, body, listing};
use crate::router::LifecyclePage;
use crate::settings::task;

pub struct Suspended {
    slot: u8,
    email: gpui_kit::Entity<InputState>,
    open: bool,
    busy: bool,
    sent: Option<String>,
    _task: Option<Task<()>>,
    _input: gpui_kit::Subscription,
    _watch: gpui_kit::Subscription,
    _leave: gpui_kit::Subscription,
}

fn valid(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    let plain = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace) && !s.contains('@');
    let last = domain.len().saturating_sub(1);
    plain(local)
        && plain(domain)
        && domain
            .char_indices()
            .any(|(i, c)| c == '.' && i > 0 && i < last)
}

impl Suspended {
    pub fn new(slot: u8, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let email = cx.new(|cx| InputState::new(window, cx).placeholder("you@example.com"));
        let input =
            cx.subscribe_in(
                &email,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    _ => {}
                },
            );
        Self {
            slot,
            email,
            open: false,
            busy: false,
            sent: None,
            _task: None,
            _input: input,
            _watch: super::watch(slot, cx),
            _leave: super::leave_when_not(slot, LifecyclePage::Suspended, Stage::Suspended, cx),
        }
    }

    fn value(&self, cx: &Context<Self>) -> String {
        self.email.read(cx).value().trim().to_owned()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let email = self.value(cx);
        if self.busy || !valid(&email) {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.busy = true;
        cx.notify();
        let core = super::core(cx);
        let sent = email.clone();
        self._task = Some(task::run_in(
            window,
            cx,
            async move { api::set_notification_email(core.api(), &id, &email).await },
            move |this, result, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.sent = Some(sent),
                    Err(err) => {
                        tracing::warn!("lifecycle: notification email failed: {err}");
                        Toasts::push(
                            window,
                            cx,
                            Toast::error(m::lc_suspended_email_save_failed()),
                        );
                    }
                }
                cx.notify();
            },
        ));
    }

    fn email_form(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(sent) = &self.sent {
            return div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(
                    Icon::hidden(IconName::Selected)
                        .size(15.0)
                        .color(theme.color(ColorToken::Success700)),
                )
                .child(
                    body(13.0, ColorToken::Fg, theme)
                        .flex_1()
                        .child(parts::rich(
                            "lc-email-sent",
                            &m::lc_suspended_email_sent(sent),
                            theme,
                        )),
                )
                .into_any_element();
        }
        let ok = valid(&self.value(cx));
        let this = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(body(13.0, ColorToken::FgMuted, theme).child(Text::new(
                "lc-email-intro".into(),
                m::lc_suspended_email_intro().into(),
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div().flex_1().child(
                            TextField::new("lc-email-field", &self.email)
                                .label(m::lc_suspended_add_email())
                                .disabled(self.busy)
                                .theme(theme),
                        ),
                    )
                    .child(
                        Button::new("lc-email-send")
                            .primary()
                            .label(m::lc_suspended_send_link())
                            .busy(self.busy)
                            .disabled(!ok)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.submit(window, cx)).ok();
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Suspended {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let slot = self.slot;
        let id = super::account_id(slot, cx).unwrap_or_default();
        let ctx = super::context(&id, cx);
        let style = super::date_style(&id, cx);
        let domain = super::email_domain(&id, cx);
        let this = cx.weak_entity();
        let seal = div().flex().justify_center().child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(60.0))
                .face(Face::new(theme.color(ColorToken::Danger100)))
                .child(
                    Icon::hidden(IconName::Secure)
                        .size(24.0)
                        .color(theme.color(ColorToken::Danger700)),
                ),
        );
        let honesty = listing(
            "lc-suspended-honesty",
            None,
            vec![
                (
                    IconName::TurnUp,
                    parts::rich(
                        "returning",
                        &m::lc_suspended_returning(super::medium(ctx.dates.suspend, &style)),
                        theme,
                    ),
                ),
                (
                    IconName::Warning,
                    Text::new(
                        "sign-in-errors".into(),
                        m::lc_suspended_sign_in_errors().into(),
                    )
                    .into_any_element(),
                ),
            ],
            theme,
        );
        let button = |id: &'static str, icon: IconName, label: &'static str| {
            Button::new(id)
                .variant(Variant::Neutral)
                .size(Size::Lg)
                .block()
                .icon(icon)
                .label(label)
                .theme(theme)
        };
        let actions = parts::actions(vec![
            Button::new("lc-suspended-restore")
                .primary()
                .size(Size::Lg)
                .block()
                .icon(IconName::Undo)
                .label(m::lc_suspended_restore())
                .theme(theme)
                .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Restore, cx))
                .into_any_element(),
            button(
                "lc-suspended-export",
                IconName::Download,
                m::lc_download_my_data(),
            )
            .on_click(move |_, _, cx| super::go(slot, LifecyclePage::Export, cx))
            .into_any_element(),
            button(
                "lc-suspended-email",
                IconName::Passkey,
                m::lc_suspended_add_email(),
            )
            .expanded(self.open)
            .on_click(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    this.open = !this.open;
                    cx.notify();
                })
                .ok();
            })
            .into_any_element(),
            button(
                "lc-suspended-support",
                IconName::Support,
                m::lc_suspended_contact_support(),
            )
            .on_click(|_, window, cx| {
                Toasts::push(window, cx, Toast::success(m::lc_suspended_support_toast()));
            })
            .into_any_element(),
        ]);
        let card = AuthStep::new("lc-suspended", m::lc_suspended_title())
            .gate(Gate::Closed)
            .lede_content(parts::rich(
                "lede",
                &m::lc_suspended_lede(super::full(ctx.dates.remove, &style)),
                theme,
            ))
            .theme(theme)
            .child(seal)
            .child(honesty)
            .child(actions)
            .when(self.open, |card| card.child(self.email_form(theme, cx)))
            .child(parts::legal(
                m::lc_suspended_foot(
                    &domain,
                    super::medium(ctx.dates.suspend, &style),
                    super::medium(ctx.dates.remove, &style),
                ),
                theme,
            ));
        parts::frame(theme, None, None, card, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::valid;

    #[test]
    fn a_notification_address_needs_a_dotted_domain() {
        assert!(valid("ada@calloway.test"));
        assert!(!valid("ada@calloway"));
        assert!(!valid("ada calloway@x.test"));
        assert!(!valid("@x.test"));
        assert!(!valid("ada@.test"));
        assert!(valid("ada@x..test"));
        assert!(!valid("ada@x."));
        assert!(!valid("a@b@c.test"));
    }
}
