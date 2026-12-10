use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Subscription, Text, Window, div,
};
use thelemail_core::api::domains::CustomDomain;
use thelemail_core::domains::store;
use thelemail_i18n::m;
use thelemail_ui::choice::{Checkbox, Mark};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::text;
use crate::services::Services;
use crate::settings::security::declined;
use crate::settings::task;

pub enum RemoveEvent {
    Removed(String),
    Closed,
}

pub struct RemoveDomain {
    account_id: String,
    domain: CustomDomain,
    confirm: Entity<InputState>,
    acknowledged: bool,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<RemoveEvent> for RemoveDomain {}

fn point(
    id: &'static str,
    line: impl Into<gpui_kit::SharedString>,
    theme: Theme,
) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(px(8.0))
        .child(
            div().flex_none().pt(px(4.0)).child(
                Icon::hidden(IconName::CircleExclamation)
                    .size(12.0)
                    .color(theme.color(ColorToken::Danger700)),
            ),
        )
        .child(
            text(13.0, ColorToken::Fg, theme)
                .flex_1()
                .child(Text::new(id.into(), line.into())),
        )
}

impl RemoveDomain {
    pub fn new(
        account_id: String,
        domain: CustomDomain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let confirm = cx.new(|cx| InputState::new(window, cx).placeholder(domain.domain.clone()));
        let subscriptions = vec![cx.subscribe(
            &confirm,
            |_: &mut Self, _, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        )];
        Self {
            account_id,
            domain,
            confirm,
            acknowledged: false,
            busy: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        self.acknowledged
            && !self.busy
            && self.confirm.read(cx).value().trim().to_lowercase() == self.domain.domain
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let id = self.domain.id.clone();
        task::run(
            cx,
            async move { store::remove(&core, &account_id, &id).await },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(RemoveEvent::Removed(this.domain.domain.clone())),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("domains: remove failed: {err:?}");
                        this.error = Some(m::settings_domains_remove_failed().to_owned());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(RemoveEvent::Closed);
        }
    }
}

impl Render for RemoveDomain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let name = self.domain.domain.clone();
        let count = u64::try_from(self.domain.address_count.max(0)).unwrap_or(0);
        let addresses = if count == 0 {
            m::settings_domains_remove_point_no_addresses().to_owned()
        } else {
            m::settings_domains_remove_point_addresses(count)
        };
        let ack = cx.weak_entity();
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        let ready = self.ready(cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div().text_color(theme.color(ColorToken::Fg)).child(
                    Spans::new(&m::settings_domains_remove_lede(&name)).text("lede", &theme),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(point(
                        "point-mail",
                        m::settings_domains_remove_point_mail(),
                        theme,
                    ))
                    .child(point("point-addresses", addresses, theme))
                    .child(point(
                        "point-shared",
                        m::settings_domains_remove_point_shared(),
                        theme,
                    ))
                    .child(point(
                        "point-registrar",
                        m::settings_domains_remove_point_registrar(),
                        theme,
                    )),
            )
            .child(
                Checkbox::new("domain-remove-ack")
                    .checked(self.acknowledged)
                    .label(m::settings_domains_remove_ack())
                    .disabled(self.busy)
                    .theme(theme)
                    .on_change(move |mark, _, cx| {
                        let _ = ack.update(cx, |this, cx| {
                            this.acknowledged = mark == Mark::On;
                            cx.notify();
                        });
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_color(theme.color(ColorToken::FgMuted)).child(
                        Spans::new(&m::settings_domains_remove_type_confirm(&name)).styled(&theme),
                    ))
                    .child(
                        TextField::new("domain-remove-confirm", &self.confirm)
                            .mono()
                            .label(m::settings_domains_remove_type_confirm(&name).plain())
                            .theme(theme),
                    ),
            );
        ConfirmDialog::new(
            "domain-remove",
            m::settings_domains_remove_title(&name),
            if self.busy {
                m::settings_domains_removing()
            } else {
                m::settings_domains_remove()
            },
        )
        .open(true)
        .danger()
        .wide()
        .icon(IconName::TrashCan)
        .cancel_label(m::settings_domains_remove_keep())
        .busy(self.busy)
        .disabled(!ready)
        .error(self.error.clone())
        .theme(theme)
        .child(body)
        .on_confirm(move |_, cx| {
            let _ = confirm.update(cx, |this, cx| this.submit(cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
    }
}
