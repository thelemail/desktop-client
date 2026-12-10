use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::addresses::manage::{self, AddressView};
use thelemail_core::compose::identities::{AccountAddress, identity_label};
use thelemail_core::domains::usable;
use thelemail_i18n::m;
use thelemail_ui::choice::Switch;
use thelemail_ui::field::{Select, SelectChanged, SelectOption};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{current, text};
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::task;

const FIELD_WIDTH: f32 = 280.0;

pub struct CatchAll {
    account_id: String,
    select: Entity<Select>,
    busy: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

fn eligible(view: &AddressView) -> Vec<AccountAddress> {
    let ids: Vec<&str> = view
        .settings
        .domains
        .iter()
        .filter(|d| usable(d))
        .map(|d| d.id.as_str())
        .collect();
    view.own
        .iter()
        .filter(|a| {
            a.custom_domain_id
                .as_deref()
                .is_some_and(|d| ids.contains(&d))
        })
        .cloned()
        .collect()
}

impl CatchAll {
    pub fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let select = cx.new(|cx| {
            Select::new("catch-all-target", Vec::new(), cx).label(m::settings_catchall_deliver_to())
        });
        let hub = cx.global::<Hub>().0.clone();
        let subscriptions = vec![
            cx.subscribe(&select, |this, _, event: &SelectChanged, cx| {
                this.retarget(event.value.to_string(), cx)
            }),
            cx.subscribe_in(&hub, window, |this, _, event, _, cx| {
                if let HubEvent::Core(
                    CoreEvent::AddressesChanged { account_id }
                    | CoreEvent::ProfileChanged { account_id },
                ) = event
                    && *account_id == this.account_id
                {
                    this.sync(cx);
                }
            }),
        ];
        let mut this = Self {
            account_id,
            select,
            busy: false,
            error: None,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(view) = current(cx, &self.account_id) else {
            return;
        };
        let options = eligible(&view)
            .into_iter()
            .map(|a| SelectOption::new(a.id.clone(), identity_label(a.name.as_deref(), &a.email)))
            .collect();
        let selected = view
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.catch_all_address_id.clone())
            .unwrap_or_default();
        self.select.update(cx, |select, cx| {
            select.set_options(options, cx);
            select.set_selected_value(&selected, cx);
        });
        cx.notify();
    }

    fn apply(&mut self, target: Option<String>, failed: &'static str, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        task::run(
            cx,
            async move { manage::set_catch_all(&core, &account_id, target.as_deref()).await },
            move |this, result, cx| {
                this.busy = false;
                if let Err(err) = result {
                    tracing::warn!("catch-all: update failed: {err:?}");
                    this.error = Some(failed.into());
                }
                this.sync(cx);
            },
        )
        .detach();
    }

    fn toggle(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !on {
            self.apply(None, m::settings_catchall_update_failed(), cx);
            return;
        }
        let Some(view) = current(cx, &self.account_id) else {
            return;
        };
        let list = eligible(&view);
        let now = view
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.catch_all_address_id.clone());
        let target = now
            .filter(|id| list.iter().any(|a| &a.id == id))
            .or_else(|| list.first().map(|a| a.id.clone()));
        match target {
            Some(id) => self.apply(Some(id), m::settings_catchall_update_failed(), cx),
            None => {
                self.error = Some(m::settings_catchall_need_address().into());
                cx.notify();
            }
        }
    }

    fn retarget(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy || id.is_empty() {
            return;
        }
        let Some(view) = current(cx, &self.account_id) else {
            return;
        };
        let now = view
            .settings
            .workspace
            .as_ref()
            .and_then(|w| w.catch_all_address_id.clone());
        if now.as_deref() == Some(id.as_str()) || !eligible(&view).iter().any(|a| a.id == id) {
            return;
        }
        self.apply(Some(id), m::settings_catchall_target_failed(), cx);
    }

    fn error_row(&self, theme: Theme) -> Option<AnyElement> {
        let error = self.error.clone()?;
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(18.0))
                .py(px(12.0))
                .border_t_1()
                .border_color(theme.color(ColorToken::BorderSoft))
                .child(
                    Icon::hidden(IconName::CircleExclamation)
                        .size(14.0)
                        .color(theme.color(ColorToken::Warning700)),
                )
                .child(
                    text(12.5, ColorToken::Warning700, theme)
                        .child(Text::new("catch-all-error".into(), error)),
                )
                .into_any_element(),
        )
    }
}

impl Render for CatchAll {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let card = SettingsCard::new("catch-all")
            .title(m::settings_catchall_title())
            .theme(theme);
        let Some(view) = current(cx, &self.account_id) else {
            return card.into_any_element();
        };
        let enabled = view
            .settings
            .workspace
            .as_ref()
            .is_some_and(|w| w.catch_all_address_id.is_some());
        let error = self.error_row(theme);
        if eligible(&view).is_empty() && !enabled {
            return card
                .child(
                    SettingsRow::new("catch-all-none")
                        .title(m::settings_catchall_route_addresses())
                        .description(m::settings_catchall_route_addresses_desc())
                        .theme(theme),
                )
                .children(error)
                .into_any_element();
        }
        let this = cx.weak_entity();
        card.child(
            SettingsRow::new("catch-all-route")
                .title(m::settings_catchall_route_mail())
                .description(m::settings_catchall_route_mail_desc())
                .control(
                    Switch::new("catch-all-switch")
                        .checked(enabled)
                        .disabled(self.busy)
                        .accessibility_label(m::settings_catchall_route_mail())
                        .theme(theme)
                        .on_change(move |on, _, cx| {
                            let _ = this.update(cx, |this, cx| this.toggle(on, cx));
                        }),
                )
                .theme(theme),
        )
        .when(enabled, |card| {
            card.child(
                SettingsRow::new("catch-all-target")
                    .title(m::settings_catchall_deliver_to())
                    .description(m::settings_catchall_deliver_to_desc())
                    .control(div().w(px(FIELD_WIDTH)).child(self.select.clone()))
                    .theme(theme),
            )
        })
        .children(error)
        .into_any_element()
    }
}
