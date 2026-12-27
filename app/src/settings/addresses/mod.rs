mod alias;
mod catch_all;
mod delegation_ceremony;
mod delegations;
mod detail;
mod forwarding;
mod forwarding_ceremony;
mod key_reveal;

use std::rc::Rc;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::zoom::px;

use gpui_kit::base::Link as LinkRoot;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Text, Window, div, relative,
};
use thelemail_core::addresses::manage::{self, AddressView, Nudge};
use thelemail_core::addresses::model::{
    AddressHealth, AddressKind, AddressPerson, AddressRow, BadgeTone as GroupTone, group_by_domain,
    initials_of,
};
use thelemail_core::realtime::Entity as HintEntity;
use thelemail_core::{CoreEvent, account, addresses};
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeStatus, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::{Align, Placement};
use thelemail_ui::overlay::{ConfirmDialog, DropdownMenu, MenuEntry, MenuItem};
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, UpgradeNudge};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};

use self::alias::AliasCeremony;
use self::catch_all::CatchAll;
pub use self::detail::{Detail, new as detail};
use super::ceremony::{CeremonyHost, Kind};
use super::task;
use crate::bridge::{Hub, HubEvent};
use crate::router::SettingsSection;
use crate::services::Services;

const USED_BY_WIDTH: f32 = 200.0;
const CHIP: f32 = 32.0;
const STACK: f32 = 24.0;

type Open = Rc<dyn Fn(SettingsSection, &mut App)>;

#[derive(Clone)]
pub struct Ctx {
    pub account_id: String,
    pub host: Entity<CeremonyHost>,
    pub open: Open,
    pub replace: Open,
    pub upgrade: Rc<dyn Fn(&mut App)>,
}

pub(crate) fn load(cx: &App, account_id: &str) {
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let id = account_id.to_owned();
    services.runtime().spawn(async move {
        tokio::join!(
            addresses::load(&core, &id),
            manage::load(&core, &id),
            account::load_billing(&core, &id),
            account::load_profile(&core, &id),
        );
        addresses::delegates::load_for_view(&core, &id).await;
    });
}

fn reload(cx: &App, account_id: &str) {
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let id = account_id.to_owned();
    services.runtime().spawn(async move {
        manage::refresh(&core, &id).await;
        addresses::delegates::load_for_view(&core, &id).await;
    });
}

pub(crate) fn current(cx: &App, account_id: &str) -> Option<AddressView> {
    manage::current_view(cx.global::<Services>().core(), account_id)
}

fn failed(cx: &App, account_id: &str) -> bool {
    let core = cx.global::<Services>().core();
    matches!(
        core.addresses().get(account_id),
        Resource::Failed { data: None, .. }
    ) || matches!(
        core.addresses().settings(account_id),
        Resource::Failed { data: None, .. }
    )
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
            CoreEvent::AddressesChanged { account_id: id }
            | CoreEvent::BillingChanged { account_id: id }
            | CoreEvent::ProfileChanged { account_id: id }
                if *id == account_id =>
            {
                cx.notify()
            }
            CoreEvent::Hint(hint)
                if hint.account_id == account_id
                    && matches!(
                        hint.kind.entity,
                        HintEntity::Address | HintEntity::SharedAlias
                    ) =>
            {
                reload(cx, &account_id)
            }
            _ => {}
        }
    })
}

pub(crate) fn launch_alias(
    ctx: &Ctx,
    members_of: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let view =
        cx.new(|cx| AliasCeremony::new(ctx.account_id.clone(), members_of, None, window, cx));
    ctx.host
        .update(cx, |host, cx| host.launch(Kind::Alias, view, cx));
}

pub(crate) fn launch_alias_on(ctx: &Ctx, domain_id: String, window: &mut Window, cx: &mut App) {
    let view =
        cx.new(|cx| AliasCeremony::new(ctx.account_id.clone(), None, Some(domain_id), window, cx));
    ctx.host
        .update(cx, |host, cx| host.launch(Kind::Alias, view, cx));
}

pub(crate) fn text(size: f32, color: ColorToken, theme: Theme) -> gpui_kit::Div {
    div()
        .min_w_0()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
        .line_height(relative(1.45))
        .text_color(theme.color(color))
}

pub(crate) fn mono(size: f32, color: ColorToken, theme: Theme) -> gpui_kit::Div {
    div()
        .min_w_0()
        .font_family(FONT_MONO.name)
        .text_size(px(size * FONT_MONO.size_adjust))
        .text_color(theme.color(color))
        .overflow_hidden()
        .text_ellipsis()
        .whitespace_nowrap()
}

pub(crate) fn chip(kind: AddressKind, size: f32, theme: Theme) -> gpui_kit::Div {
    div()
        .flex_none()
        .size(px(size))
        .face(Face::new(theme.color(ColorToken::Pine100)))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::hidden(if kind == AddressKind::Shared {
                IconName::Team
            } else {
                IconName::At
            })
            .size(size * 0.47)
            .color(theme.color(ColorToken::Pine700)),
        )
}

fn summary_part(icon: IconName, line: String, color: ColorToken, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .child(Icon::hidden(icon).size(12.0).color(theme.color(color)))
        .child(text(12.0, color, theme).child(line))
        .into_any_element()
}

fn summary_line(row: &AddressRow, theme: Theme) -> Option<AnyElement> {
    let mut parts = Vec::new();
    if row.health == AddressHealth::Suspended {
        parts.push(summary_part(
            IconName::Error,
            m::settings_address_suspended_line(&row.domain),
            ColorToken::Warning700,
            theme,
        ));
    }
    for (icon, line, color) in [
        (IconName::Passkey, &row.signer_summary, ColorToken::FgMuted),
        (IconName::Forward, &row.forward_summary, ColorToken::FgMuted),
        (IconName::Snoozed, &row.pending_summary, ColorToken::Info700),
    ] {
        if !line.is_empty() {
            parts.push(summary_part(icon, line.clone(), color, theme));
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(
        div()
            .mt(px(4.0))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(14.0))
            .gap_y(px(5.0))
            .children(parts)
            .into_any_element(),
    )
}

pub(crate) fn row_badges(row: &AddressRow, shared: bool, theme: Theme) -> Vec<AnyElement> {
    let id = |tag: &str| SharedString::from(format!("address-{}-{tag}", row.id));
    let mut out = Vec::new();
    if row.is_primary {
        out.push(
            Badge::new(id("primary"), m::settings_address_primary())
                .tone(BadgeTone::Brand)
                .theme(theme)
                .into_any_element(),
        );
    }
    if shared && row.kind == AddressKind::Shared {
        out.push(
            Badge::new(id("shared"), m::settings_address_shared())
                .tone(BadgeTone::Neutral)
                .theme(theme)
                .into_any_element(),
        );
    }
    if row.rotation_required {
        out.push(
            Badge::new(id("rotate"), m::settings_address_needs_new_key())
                .status(BadgeStatus::Warning)
                .theme(theme)
                .into_any_element(),
        );
    }
    let health = match row.health {
        AddressHealth::Suspended => Some(m::settings_address_suspended()),
        AddressHealth::Paused if shared => Some(m::settings_domains_status_paused()),
        _ => None,
    };
    if let Some(label) = health {
        out.push(
            Badge::new(id("health"), label)
                .status(BadgeStatus::Warning)
                .theme(theme)
                .into_any_element(),
        );
    }
    out
}

pub(crate) fn person_avatar(
    cx: &mut App,
    account_id: &str,
    key: &str,
    person: &AddressPerson,
    size: f32,
    theme: Theme,
) -> AnyElement {
    crate::avatars::person_avatar(
        cx,
        SharedString::from(format!("{key}-{}", person.account_id)),
        account_id,
        &person.name,
        &person.email,
        &initials_of(&person.name, &person.email),
    )
    .size(size)
    .theme(theme)
    .into_any_element()
}

pub struct Addresses {
    ctx: Ctx,
    catch_all: Entity<CatchAll>,
    removing: Option<AddressRow>,
    removal_busy: bool,
    removal_error: Option<SharedString>,
    promote_failed: Option<String>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, window: &mut Window, cx: &mut App) -> Entity<Addresses> {
    cx.new(|cx| Addresses::new(ctx, window, cx))
}

impl Addresses {
    fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let catch_all = cx.new(|cx| CatchAll::new(ctx.account_id.clone(), window, cx));
        let subscriptions = vec![watch(ctx.account_id.clone(), window, cx)];
        load(cx, &ctx.account_id);
        Self {
            ctx,
            catch_all,
            removing: None,
            removal_busy: false,
            removal_error: None,
            promote_failed: None,
            _subscriptions: subscriptions,
        }
    }

    fn promote(&mut self, row: &AddressRow, cx: &mut Context<Self>) {
        self.promote_failed = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let id = row.id.clone();
        task::run(
            cx,
            async move {
                manage::make_primary(&core, &account_id, &id)
                    .await
                    .map_err(|err| (id, err))
            },
            |this, result, cx| {
                if let Err((id, err)) = result {
                    tracing::warn!("addresses: make primary failed: {err:?}");
                    this.promote_failed = Some(id);
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn ask_removal(&mut self, row: AddressRow, cx: &mut Context<Self>) {
        self.removal_error = None;
        self.removing = Some(row);
        cx.notify();
    }

    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.removing.clone() else {
            return;
        };
        if self.removal_busy {
            return;
        }
        self.removal_busy = true;
        self.removal_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { manage::remove(&core, &account_id, &row).await },
            |this, result, cx| {
                this.removal_busy = false;
                match result {
                    Ok(()) => this.removing = None,
                    Err(err) => {
                        tracing::warn!("addresses: remove failed: {err:?}");
                        this.removal_error = Some(m::settings_address_remove_failed().into());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn close_removal(&mut self, cx: &mut Context<Self>) {
        if !self.removal_busy {
            self.removing = None;
            cx.notify();
        }
    }

    fn intro(&self, view: &AddressView, theme: Theme) -> AnyElement {
        let ctx = self.ctx.clone();
        div()
            .flex()
            .items_start()
            .gap(px(20.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(text(13.5, ColorToken::FgMuted, theme).child(Text::new(
                        "addresses-lede".into(),
                        m::settings_address_list_lede().into(),
                    )))
                    .when_some(view.note.clone(), |el, note| {
                        el.child(
                            text(12.5, ColorToken::FgMuted, theme)
                                .child(Text::new("addresses-note".into(), note.into())),
                        )
                    }),
            )
            .when(view.can_add, |el| {
                el.child(
                    Button::new("addresses-add")
                        .primary()
                        .icon(IconName::Add)
                        .label(m::settings_address_add_alias())
                        .theme(theme)
                        .on_click(move |_, window, cx| launch_alias(&ctx, None, window, cx)),
                )
            })
            .into_any_element()
    }

    fn row(&self, row: &AddressRow, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let open = self.ctx.open.clone();
        let id = row.id.clone();
        let main = LinkRoot::new(SharedString::from(format!("address-open-{}", row.id)))
            .accessibility_label(SharedString::from(row.email.clone()))
            .on_activate(move |_, _, cx| open(SettingsSection::Address(id.clone()), cx))
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(chip(row.kind, CHIP, theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                text(13.5, ColorToken::FgStrong, theme)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row.title.clone()),
                            )
                            .children(row_badges(row, false, theme)),
                    )
                    .child(mono(12.0, ColorToken::FgMuted, theme).child(row.email.clone()))
                    .when_some(summary_line(row, theme), |el, line| el.child(line)),
            );
        let people: Vec<AnyElement> = row
            .people
            .iter()
            .take(3)
            .enumerate()
            .map(|(i, p)| {
                let key = format!("address-used-{}", row.id);
                div()
                    .when(i > 0, |el| el.ml(px(-6.0)))
                    .face(
                        Face::new(theme.color(ColorToken::Surface))
                            .edge_width(theme.color(ColorToken::Surface), 2.0),
                    )
                    .child(person_avatar(
                        cx,
                        &self.ctx.account_id,
                        &key,
                        p,
                        STACK,
                        theme,
                    ))
                    .into_any_element()
            })
            .collect();
        let used = div()
            .flex_none()
            .w(px(USED_BY_WIDTH))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex().items_center().children(people))
            .child(
                text(12.5, ColorToken::FgMuted, theme)
                    .flex_1()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(Text::new(
                        SharedString::from(format!("address-used-by-{}", row.id)).into(),
                        row.used_by.clone().into(),
                    )),
            );
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .px(px(18.0))
                    .py(px(12.0))
                    .child(main)
                    .child(used)
                    .child(self.menu(row, theme, cx)),
            )
            .when(
                self.promote_failed.as_deref() == Some(row.id.as_str()),
                |el| {
                    el.child(
                        text(12.5, ColorToken::Danger700, theme)
                            .px(px(18.0))
                            .pb(px(10.0))
                            .child(Text::new(
                                SharedString::from(format!("address-promote-failed-{}", row.id))
                                    .into(),
                                m::settings_address_promote_failed().into(),
                            )),
                    )
                },
            )
            .into_any_element()
    }

    fn menu(&self, row: &AddressRow, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let mut entries: Vec<MenuEntry> = Vec::new();
        let open_item = |label: &'static str, icon: IconName| {
            let open = self.ctx.open.clone();
            let id = row.id.clone();
            MenuItem::new(label)
                .icon(icon)
                .on_select(move |_, cx| open(SettingsSection::Address(id.clone()), cx))
        };
        entries.push(open_item(m::common_open(), IconName::Right).into());
        if row.can_promote {
            let this = this.clone();
            let target = row.clone();
            entries.push(
                MenuItem::new(m::settings_address_make_primary())
                    .icon(IconName::Starred)
                    .on_select(move |_, cx| {
                        let _ = this.update(cx, |this, cx| this.promote(&target, cx));
                    })
                    .into(),
            );
        }
        if row.can_rename {
            entries.push(open_item(m::settings_address_rename(), IconName::Compose).into());
        }
        if row.can_manage_people
            && let Some(alias) = row.shared_alias_id.clone()
        {
            let ctx = self.ctx.clone();
            entries.push(
                MenuItem::new(m::settings_address_manage_people())
                    .icon(IconName::Team)
                    .on_select(move |window, cx| {
                        launch_alias(&ctx, Some(alias.clone()), window, cx)
                    })
                    .into(),
            );
        }
        if row.can_remove {
            let this = this.clone();
            let target = row.clone();
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuItem::new(m::settings_address_remove())
                    .icon(IconName::Trash)
                    .danger()
                    .on_select(move |_, cx| {
                        let target = target.clone();
                        let _ = this.update(cx, |this, cx| this.ask_removal(target, cx));
                    })
                    .into(),
            );
        }
        DropdownMenu::new(SharedString::from(format!("address-menu-{}", row.id)))
            .width(220.0)
            .placement(Placement::Bottom)
            .align(Align::End)
            .theme(theme)
            .entries(entries)
            .trigger(move |open, toggle, focus| {
                Button::new("address-menu-trigger")
                    .track_focus(&focus)
                    .variant(Variant::Ghost)
                    .size(Size::IconSm)
                    .icon(IconName::More)
                    .accessibility_label(m::settings_address_actions())
                    .expanded(open)
                    .theme(theme)
                    .on_click(move |_, window, cx| toggle(window, cx))
            })
            .into_any_element()
    }

    fn group_card(
        &self,
        index: usize,
        group: &thelemail_core::addresses::model::AddressGroup,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let badge = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .when_some(group.badge.clone(), |el, (label, tone)| {
                el.child(
                    Badge::new(
                        SharedString::from(format!("address-group-badge-{index}")),
                        label,
                    )
                    .tone(match tone {
                        GroupTone::Brand => BadgeTone::Brand,
                        GroupTone::Neutral => BadgeTone::Neutral,
                        GroupTone::Warning => BadgeTone::Warning,
                    })
                    .theme(theme),
                )
            })
            .child(
                text(12.0, ColorToken::FgFaint, theme)
                    .child(Text::new("count".into(), group.count.clone().into())),
            );
        let head = div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(18.0))
            .py(px(8.0))
            .font_family(FONT_SANS.name)
            .text_size(px(11.0 * FONT_SANS.size_adjust))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme.color(ColorToken::FgMuted))
            .child(div().flex_1().child(Text::new(
                "col-address".into(),
                m::settings_address_col_address().into(),
            )))
            .child(div().w(px(USED_BY_WIDTH)).child(Text::new(
                "col-used-by".into(),
                m::settings_address_col_used_by().into(),
            )))
            .child(div().w(px(28.0)));
        let rows: Vec<AnyElement> = group.rows.iter().map(|r| self.row(r, theme, cx)).collect();
        SettingsCard::new(SharedString::from(format!("address-group-{index}")))
            .title(group.domain.clone())
            .badge(badge)
            .theme(theme)
            .child(head)
            .children(rows)
            .into_any_element()
    }

    fn removal(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self.removing.as_ref()?;
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        Some(
            ConfirmDialog::new(
                "address-remove",
                m::settings_address_remove_title(),
                m::settings_address_remove(),
            )
            .open(true)
            .danger()
            .icon(IconName::Trash)
            .subtitle(row.email.clone())
            .busy(self.removal_busy)
            .error(self.removal_error.clone())
            .theme(theme)
            .child(div().child(Text::new(
                "body".into(),
                m::settings_address_remove_body().into(),
            )))
            .on_confirm(move |_, cx| {
                let _ = confirm.update(cx, |this, cx| this.confirm_removal(cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| this.close_removal(cx));
            })
            .into_any_element(),
        )
    }
}

impl Render for Addresses {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let account_id = self.ctx.account_id.clone();
        let Some(view) = current(cx, &account_id) else {
            let state = if failed(cx, &account_id) {
                let id = account_id.clone();
                LoadState::error("addresses-failed", m::settings_load_failed())
                    .on_retry(move |_, _, cx| load(cx, &id))
                    .theme(theme)
            } else {
                LoadState::loading("addresses-loading", m::common_loading())
                    .rows(4)
                    .theme(theme)
            };
            return div().child(state).into_any_element();
        };
        let rows = view.rows();
        let empty = rows.is_empty();
        let groups = group_by_domain(&view.context, rows);
        let intro = self.intro(&view, theme);
        let cards: Vec<AnyElement> = groups
            .iter()
            .enumerate()
            .map(|(i, g)| self.group_card(i, g, theme, cx))
            .collect();
        let upgrade = self.ctx.upgrade.clone();
        let nudge = view.nudge.clone().map(|nudge| {
            let (title, desc) = match nudge {
                Nudge::Paid => (
                    m::settings_address_nudge_paid_title().to_owned(),
                    m::settings_address_nudge_paid_desc(),
                ),
                Nudge::Shared { domain } => (
                    m::settings_address_nudge_shared_title(&domain),
                    m::settings_address_nudge_shared_desc(),
                ),
            };
            UpgradeNudge::new("addresses-upgrade", title, desc)
                .theme(theme)
                .on_click(move |_, _, cx| upgrade(cx))
        });
        let removal = self.removal(theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(intro)
            .children(cards)
            .when(empty, |el| {
                el.child(text(13.0, ColorToken::FgMuted, theme).child(Text::new(
                    "addresses-empty".into(),
                    m::settings_address_empty().into(),
                )))
            })
            .when(view.role_known && !view.manage, |el| {
                el.child(text(13.0, ColorToken::FgMuted, theme).child(Text::new(
                    "addresses-admin-only".into(),
                    m::settings_address_admin_only().into(),
                )))
            })
            .children(nudge)
            .when(view.settings.workspace_error.is_some(), |el| {
                el.child(text(13.0, ColorToken::Danger700, theme).child(Text::new(
                    "addresses-workspace-failed".into(),
                    m::settings_load_failed().into(),
                )))
            })
            .when(view.owner, |el| el.child(self.catch_all.clone()))
            .children(removal)
            .into_any_element()
    }
}
