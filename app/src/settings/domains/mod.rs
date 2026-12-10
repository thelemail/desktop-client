mod new;
mod polling;
mod records;
mod remove;
mod wizard;

use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Task, Text, Window,
    div,
};
use thelemail_core::addresses::manage;
use thelemail_core::api::domains::CustomDomain;
use thelemail_core::domains::poll::LIST_EVERY;
use thelemail_core::domains::{
    BadgeKind, DomainState, DomainStep, LADDER, check_running, current_reason, domain_badge,
    ownership_lapsing, reason_message, reason_stands, step_complete, step_running, steps_left,
    store,
};
use thelemail_core::{CoreEvent, account, addresses};
use thelemail_i18n::m;
use thelemail_i18n::relative::{format_moment, time_since};
use thelemail_ui::badge::{Badge, BadgeStatus};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::{Align, DropdownMenu, MenuItem, Placement, Toast, Toasts};
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, UpgradeNudge};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL, RADIUS_SURFACE};

pub use self::new::{NewDomain, new as new_domain};
use self::polling::{Polling, Run, clock};
use self::remove::{RemoveDomain, RemoveEvent};
pub use self::wizard::{Wizard, new as wizard};
use super::addresses::{Ctx, mono, text};
use super::security::{date_style, millis};
use crate::bridge::{Hub, HubEvent};
use crate::router::SettingsSection;
use crate::services::Services;

pub(crate) fn load(cx: &App, account_id: &str) {
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let id = account_id.to_owned();
    services.runtime().spawn(async move {
        tokio::join!(
            store::load(&core, &id),
            manage::load(&core, &id),
            addresses::load(&core, &id),
            account::load_billing(&core, &id),
            account::load_settings(&core, &id),
        );
    });
}

pub(crate) fn watch<T: 'static>(
    account_id: String,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Subscription {
    let hub = cx.global::<Hub>().0.clone();
    cx.subscribe_in(&hub, window, move |_, _, event, _, cx| {
        let HubEvent::Core(event) = event else {
            return;
        };
        match event {
            CoreEvent::DomainsChanged { account_id: id }
            | CoreEvent::AddressesChanged { account_id: id }
            | CoreEvent::BillingChanged { account_id: id }
            | CoreEvent::SettingsChanged { account_id: id }
                if *id == account_id =>
            {
                cx.notify()
            }
            _ => {}
        }
    })
}

pub(crate) fn server_now(cx: &App) -> i64 {
    let core = cx.global::<Services>().core();
    thelemail_core::accounts::now_ms().saturating_add(core.net().clock_offset_ms())
}

pub(crate) fn can_manage(cx: &App, account_id: &str) -> bool {
    cx.global::<Services>()
        .core()
        .addresses()
        .settings(account_id)
        .data()
        .is_some_and(|s| s.can_manage(account_id))
}

pub(crate) fn can_add_domains(cx: &App, account_id: &str) -> Option<bool> {
    cx.global::<Services>()
        .core()
        .account()
        .billing(account_id)
        .data()
        .map(|b| b.can_add_domains())
}

pub(crate) fn since(at: Option<&str>, now: i64) -> String {
    match at.and_then(millis) {
        Some(at) => time_since(at, now),
        None => m::settings_domains_never().to_owned(),
    }
}

pub(crate) fn moment(at: &str, account_id: &str, cx: &App) -> String {
    millis(at)
        .map(|at| format_moment(at, &date_style(account_id, cx)))
        .unwrap_or_default()
}

pub(crate) fn badge_status(kind: BadgeKind) -> BadgeStatus {
    match kind {
        BadgeKind::Success => BadgeStatus::Success,
        BadgeKind::Warning => BadgeStatus::Warning,
        BadgeKind::Info => BadgeStatus::Info,
        BadgeKind::Neutral => BadgeStatus::Neutral,
    }
}

pub(crate) fn warn_line(id: impl Into<SharedString>, line: String, theme: Theme) -> AnyElement {
    let id: SharedString = id.into();
    div()
        .id(id)
        .flex()
        .items_start()
        .gap(px(7.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(ColorToken::Warning100))
        .child(
            div().flex_none().pt(px(2.0)).child(
                Icon::hidden(IconName::CircleExclamation)
                    .size(13.0)
                    .color(theme.color(ColorToken::Warning700)),
            ),
        )
        .child(
            text(12.0, ColorToken::Warning700, theme)
                .flex_1()
                .child(Text::new("line".into(), line.into())),
        )
        .into_any_element()
}

fn spawn_load(cx: &App, account_id: &str) -> Run {
    let core = cx.global::<Services>().core().clone();
    let id: Arc<str> = account_id.into();
    Rc::new(move || {
        let core = core.clone();
        let id = id.clone();
        Box::pin(async move { store::load(&core, &id).await })
    })
}

pub struct Domains {
    ctx: Ctx,
    removing: Option<Entity<RemoveDomain>>,
    polling: Option<Polling>,
    _clock: Task<()>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Domains> {
    cx.new(|cx| Domains::new(ctx, window, cx))
}

impl Domains {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![watch(ctx.account_id.clone(), window, cx)];
        load(cx, &ctx.account_id);
        Self {
            ctx,
            removing: None,
            polling: None,
            _clock: clock(cx),
            _subscriptions: subscriptions,
        }
    }

    fn list(&self, cx: &App) -> Resource<store::DomainList, thelemail_core::api::ApiError> {
        cx.global::<Services>()
            .core()
            .domains()
            .list(&self.ctx.account_id)
    }

    fn sync_polling(&mut self, running: bool, window: &mut Window, cx: &mut Context<Self>) {
        match (running, self.polling.is_some()) {
            (true, false) => {
                let run = spawn_load(cx, &self.ctx.account_id);
                self.polling = Some(Polling::start(LIST_EVERY, run, window, cx));
            }
            (false, true) => self.polling = None,
            _ => {}
        }
    }

    fn ask_removal(&mut self, domain: CustomDomain, window: &mut Window, cx: &mut Context<Self>) {
        let dialog =
            cx.new(|cx| RemoveDomain::new(self.ctx.account_id.clone(), domain, window, cx));
        self._subscriptions.push(cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &RemoveEvent, window, cx| {
                if let RemoveEvent::Removed(name) = event {
                    Toasts::push(
                        window,
                        cx,
                        Toast::success(m::settings_domains_removed_flash(name)),
                    );
                }
                this.removing = None;
                cx.notify();
            },
        ));
        self.removing = Some(dialog);
        cx.notify();
    }

    fn meta(&self, d: &CustomDomain, manage: bool, now: i64, cx: &App) -> String {
        let account_id = &self.ctx.account_id;
        if ownership_lapsing(d)
            && let Some(release) = d.release_at.as_deref()
        {
            let deadline = moment(release, account_id, cx);
            return if manage {
                m::settings_domains_meta_lapsing(deadline)
            } else {
                m::settings_domains_meta_lapsing_member(deadline)
            };
        }
        if let Some(check) = &d.check {
            let deadline = check.deadline_at.as_deref().unwrap_or_default();
            if check_running(d) {
                return m::settings_domains_meta_running(
                    moment(deadline, account_id, cx),
                    since(check.last_checked_at.as_deref(), now),
                );
            }
            if let Some(at) = millis(deadline) {
                return m::settings_domains_meta_expired(time_since(at, now));
            }
        }
        let checked = since(d.last_checked_at.as_deref(), now);
        if step_complete(d, DomainStep::Done) {
            m::settings_domains_checked(checked)
        } else {
            m::settings_domains_steps_left(steps_left(d) as u64, checked)
        }
    }

    fn progress(&self, d: &CustomDomain, theme: Theme) -> AnyElement {
        let stages = LADDER.into_iter().enumerate().map(|(i, step)| {
            let done = step_complete(d, step);
            let pip = if step == DomainStep::Ownership && ownership_lapsing(d) {
                ColorToken::Warning500
            } else if step_running(d, step) {
                ColorToken::Pine500
            } else if done {
                ColorToken::Success500
            } else {
                ColorToken::BorderStrong
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(theme.color(pip)),
                )
                .child(
                    text(
                        11.5,
                        if done {
                            ColorToken::FgMuted
                        } else {
                            ColorToken::FgFaint
                        },
                        theme,
                    )
                    .child(Text::new(
                        ElementId::Name(format!("stage-{i}").into()),
                        step.label().into(),
                    )),
                )
        });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(16.0))
            .children(stages)
            .into_any_element()
    }

    fn row(
        &self,
        d: &CustomDomain,
        manage: bool,
        now: i64,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let badge = domain_badge(d);
        let live = badge.state == DomainState::Live;
        let reason = current_reason(d);
        let why = reason_stands(d, reason)
            .then(|| reason_message(reason))
            .flatten();
        let open = self.ctx.open.clone();
        let id = d.id.clone();
        let setup = Button::new(SharedString::from(format!("domain-setup-{}", d.id)))
            .variant(if live {
                Variant::Tonal
            } else {
                Variant::Primary
            })
            .label(if live {
                m::settings_domains_review_setup()
            } else {
                m::settings_domains_continue_setup()
            })
            .when(!live, |b| b.trailing(IconName::ArrowRight))
            .theme(theme)
            .on_click(move |_, _, cx| open(SettingsSection::Domain(id.clone()), cx));
        let menu = manage.then(|| {
            let this = cx.weak_entity();
            let target = d.clone();
            DropdownMenu::new(SharedString::from(format!("domain-menu-{}", d.id)))
                .width(200.0)
                .placement(Placement::Bottom)
                .align(Align::End)
                .theme(theme)
                .entries(vec![
                    MenuItem::new(m::settings_domains_remove())
                        .icon(IconName::TrashCan)
                        .danger()
                        .on_select(move |window, cx| {
                            let target = target.clone();
                            let _ =
                                this.update(cx, |this, cx| this.ask_removal(target, window, cx));
                        })
                        .into(),
                ])
                .trigger(move |open, toggle, focus| {
                    Button::new("domain-menu-trigger")
                        .track_focus(&focus)
                        .variant(Variant::Ghost)
                        .size(Size::IconSm)
                        .icon(IconName::EllipsisVertical)
                        .accessibility_label(m::settings_domains_actions_aria())
                        .expanded(open)
                        .theme(theme)
                        .on_click(move |_, window, cx| toggle(window, cx))
                })
        });
        div()
            .id(SharedString::from(format!("domain-row-{}", d.id)))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(15.0))
            .border_1()
            .rounded(px(RADIUS_SURFACE))
            .border_color(theme.color(if live {
                ColorToken::Border
            } else {
                ColorToken::BorderStrong
            }))
            .bg(theme.color(if live {
                ColorToken::BgRaised
            } else {
                ColorToken::Surface
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        mono(14.0, ColorToken::FgStrong, theme)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Text::new("name".into(), d.domain.clone().into())),
                    )
                    .child(
                        Badge::new(
                            SharedString::from(format!("domain-badge-{}", d.id)),
                            badge.label,
                        )
                        .status(badge_status(badge.kind))
                        .theme(theme),
                    ),
            )
            .child(self.progress(d, theme))
            .when_some(why, |el, why| {
                el.child(warn_line(
                    format!("domain-why-{}", d.id),
                    why.to_owned(),
                    theme,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        text(11.5, ColorToken::FgFaint, theme)
                            .flex_1()
                            .child(Text::new(
                                "meta".into(),
                                self.meta(d, manage, now, cx).into(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(setup)
                            .children(menu),
                    ),
            )
            .into_any_element()
    }

    fn footer(&self, theme: Theme, cx: &App) -> Option<AnyElement> {
        let open = self.ctx.open.clone();
        let upgrade = self.ctx.upgrade.clone();
        let element = match can_add_domains(cx, &self.ctx.account_id)? {
            false => UpgradeNudge::new(
                "domains-upgrade",
                m::settings_domains_nudge_title(),
                m::settings_domains_nudge_desc(),
            )
            .theme(theme)
            .on_click(move |_, _, cx| upgrade(cx))
            .into_any_element(),
            true => Button::new("domains-add")
                .primary()
                .icon(IconName::Plus)
                .label(m::settings_domains_add())
                .theme(theme)
                .on_click(move |_, _, cx| open(SettingsSection::NewDomain, cx))
                .into_any_element(),
        };
        Some(
            div()
                .flex()
                .px(px(18.0))
                .py(px(14.0))
                .child(element)
                .into_any_element(),
        )
    }
}

impl Render for Domains {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let account_id = self.ctx.account_id.clone();
        let list = self.list(cx);
        let running = list
            .data()
            .is_some_and(|l| l.domains.iter().any(check_running));
        self.sync_polling(running, window, cx);
        let manage = can_manage(cx, &account_id);
        let now = server_now(cx);
        let body = match (&list, list.data()) {
            (_, Some(data)) if data.domains.is_empty() => {
                EmptyState::new("domains-empty", m::settings_domains_empty())
                    .icon(IconName::Globe)
                    .compact()
                    .theme(theme)
                    .into_any_element()
            }
            (_, Some(data)) => {
                let rows: Vec<AnyElement> = data
                    .domains
                    .iter()
                    .map(|d| self.row(d, manage, now, theme, cx))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(18.0))
                    .py(px(16.0))
                    .children(rows)
                    .into_any_element()
            }
            (Resource::Failed { .. }, None) => {
                let id = account_id.clone();
                LoadState::error("domains-failed", m::settings_domains_load_failed())
                    .on_retry(move |_, _, cx| load(cx, &id))
                    .theme(theme)
                    .into_any_element()
            }
            _ => LoadState::loading("domains-loading", m::settings_domains_loading())
                .rows(2)
                .theme(theme)
                .into_any_element(),
        };
        let stale = list.data().is_some() && list.error().is_some();
        let footer = self.footer(theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(text(13.5, ColorToken::FgMuted, theme).child(Text::new(
                "domains-desc".into(),
                m::settings_domains_desc().into(),
            )))
            .child(
                SettingsCard::new("domains-card")
                    .title(m::settings_domains_title())
                    .theme(theme)
                    .child(body)
                    .children(footer)
                    .when(stale, |card| {
                        card.child(div().px(px(18.0)).py(px(12.0)).child(warn_line(
                            "domains-stale",
                            m::settings_domains_load_failed().to_owned(),
                            theme,
                        )))
                    }),
            )
            .children(self.removing.clone())
            .into_any_element()
    }
}

pub(crate) fn is_gone(cx: &App, account_id: &str, domain_id: &str) -> bool {
    matches!(
        cx.global::<Services>()
            .core()
            .domains()
            .detail(account_id, domain_id)
            .error(),
        Some(thelemail_core::api::ApiError::NotFound(_))
    )
}
