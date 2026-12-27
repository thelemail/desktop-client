pub mod account;
pub mod addresses;
pub mod app;
pub mod ceremony;
pub mod data;
pub mod domains;
pub mod mail;
pub mod page;
pub mod profile;
pub mod security;
pub mod task;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, Task, Text, Window, div, relative,
};
use thelemail_core::CoreEvent;
use thelemail_core::account::draft::{Draft, SaveState};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::nav_row::NavRow;
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::settings::{CONTENT_MAX, CONTENT_PAD_BOTTOM, CONTENT_PAD_TOP, CONTENT_PAD_X};
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use self::ceremony::{CeremonyHost, HostEvent};
use self::data::{Group, groups, label, nav_section};
use crate::bridge::{Hub, HubEvent};
use crate::language::Language;
use crate::nav::navigator;
use crate::offline_scope::{self, OfflineSection};
use crate::router::{AccountPage, LifecyclePage, Route, SettingsSection};
use crate::services::Services;

const NAV_WIDTH: f32 = 250.0;
const NARROW: f32 = 900.0;
const COMPACT: f32 = 760.0;
const HEADER_HEIGHT: f32 = 52.0;
const NAV_TOP: f32 = 38.0;
const HEADER_HEIGHT_COMPACT: f32 = 46.0;
const STATUS_ICON: f32 = 14.0;

pub struct Settings {
    account_id: String,
    slot: u8,
    section: SettingsSection,
    draft: Arc<Draft>,
    scrolls: HashMap<SettingsSection, ScrollHandle>,
    offline: Option<Entity<OfflineSection>>,
    security: Option<Entity<security::Security>>,
    privacy: Option<Entity<security::privacy::Privacy>>,
    sending: Option<Entity<mail::sending::Sending>>,
    profile: Option<Entity<profile::Profile>>,
    addresses: Option<Entity<addresses::Addresses>>,
    address: Option<Entity<addresses::Detail>>,
    domains: Option<Entity<domains::Domains>>,
    new_domain: Option<Entity<domains::NewDomain>>,
    domain: Option<Entity<domains::Wizard>>,
    account: Option<Entity<account::Account>>,
    reading: Option<Entity<mail::reading::Reading>>,
    blocked: Option<Entity<mail::blocked::Blocked>>,
    collections: Option<Entity<mail::collections::Collections>>,
    import: Option<Entity<mail::import::Import>>,
    search: Option<Entity<mail::search::Search>>,
    region: Option<Entity<app::region::Region>>,
    notify: Option<Entity<app::notify::Notify>>,
    ceremonies: Entity<CeremonyHost>,
    failures_seen: u64,
    runtime: tokio::runtime::Handle,
    _subscriptions: Vec<Subscription>,
    _watch: Task<()>,
}

pub fn new(
    account_id: String,
    slot: u8,
    section: SettingsSection,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Settings> {
    cx.new(|cx| Settings::new(account_id, slot, section, window, cx))
}

impl Settings {
    fn new(
        account_id: String,
        slot: u8,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime().clone();
        let draft = {
            let _guard = runtime.enter();
            Draft::for_core(&core, account_id.clone())
        };
        runtime.spawn({
            let draft = draft.clone();
            async move { draft.hydrate().await }
        });
        let mut changes = draft.subscribe();
        let watch = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, _| {
            if let HubEvent::Core(CoreEvent::SettingsChanged { account_id }) = event
                && *account_id == this.account_id
            {
                let _guard = this.runtime.enter();
                this.draft.sync();
            }
        });
        let relabel = cx.observe_global::<Language>(|this: &mut Self, cx| {
            this.forget_hidden_pages();
            cx.notify();
        });
        let ceremonies = ceremony::new(cx);
        let done = cx.subscribe_in(&ceremonies, window, |_, _, event, window, cx| {
            let HostEvent::Completed(kind) = *event;
            ceremony::announce_done(kind, window, cx);
        });
        let failures_seen = draft.snapshot().failures;
        Self {
            account_id,
            slot,
            section,
            draft,
            scrolls: HashMap::new(),
            offline: None,
            security: None,
            privacy: None,
            sending: None,
            profile: None,
            addresses: None,
            address: None,
            domains: None,
            new_domain: None,
            domain: None,
            account: None,
            reading: None,
            blocked: None,
            collections: None,
            import: None,
            search: None,
            region: None,
            notify: None,
            ceremonies,
            failures_seen,
            runtime,
            _subscriptions: vec![events, done, relabel],
            _watch: watch,
        }
    }

    pub fn is_for(&self, account_id: &str, slot: u8) -> bool {
        self.account_id == account_id && self.slot == slot
    }

    pub fn show(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.section == section {
            return;
        }
        self.flush();
        if self.section == SettingsSection::NewDomain {
            self.new_domain = None;
        }
        self.section = section;
        cx.notify();
    }

    fn forget_hidden_pages(&mut self) {
        let shown = &self.section;
        let keep = |section: SettingsSection| *shown == section;
        if !keep(SettingsSection::Offline) {
            self.offline = None;
        }
        if !keep(SettingsSection::Security) {
            self.security = None;
        }
        if !keep(SettingsSection::Privacy) {
            self.privacy = None;
        }
        if !keep(SettingsSection::Sending) {
            self.sending = None;
        }
        if !keep(SettingsSection::Profile) {
            self.profile = None;
        }
        if !keep(SettingsSection::Addresses) {
            self.addresses = None;
        }
        if !matches!(shown, SettingsSection::Address(_)) {
            self.address = None;
        }
        if !keep(SettingsSection::Domains) {
            self.domains = None;
        }
        if !keep(SettingsSection::NewDomain) {
            self.new_domain = None;
        }
        if !matches!(shown, SettingsSection::Domain(_)) {
            self.domain = None;
        }
        if !keep(SettingsSection::Account) {
            self.account = None;
        }
        if !keep(SettingsSection::Reading) {
            self.reading = None;
        }
        if !keep(SettingsSection::Blocked) {
            self.blocked = None;
        }
        if !keep(SettingsSection::Collections) {
            self.collections = None;
        }
        if !keep(SettingsSection::Import) {
            self.import = None;
        }
        if !keep(SettingsSection::Notify) {
            self.notify = None;
        }
        if !keep(SettingsSection::Search) {
            self.search = None;
        }
    }

    fn flush(&self) {
        let _guard = self.runtime.enter();
        self.draft.flush_pending();
    }

    pub fn retry(&self) {
        let _guard = self.runtime.enter();
        self.draft.retry();
    }

    fn open(&self, section: SettingsSection, cx: &mut App) {
        let slot = self.slot;
        navigator(cx).update(cx, |nav, cx| {
            nav.push(
                Route::Account {
                    slot,
                    page: AccountPage::Settings(section),
                },
                cx,
            )
        });
    }

    fn replace(&self, section: SettingsSection, cx: &mut App) {
        let slot = self.slot;
        navigator(cx).update(cx, |nav, cx| {
            nav.replace(
                Route::Account {
                    slot,
                    page: AccountPage::Settings(section),
                },
                cx,
            )
        });
    }

    fn back_to_mail(&self, cx: &mut App) {
        let slot = self.slot;
        navigator(cx).update(cx, |nav, cx| {
            let route = nav.mail_route(slot);
            nav.push(route, cx);
        });
    }

    fn opener(&self, section: SettingsSection, cx: &mut Context<Self>) -> Rc<dyn Fn(&mut App)> {
        let this = cx.weak_entity();
        Rc::new(move |cx| {
            let section = section.clone();
            let _ = this.update(cx, |this, cx| this.open(section, cx));
        })
    }

    fn security_ctx(&self, cx: &App) -> security::Ctx {
        security::Ctx {
            account_id: self.account_id.clone(),
            email: self.email(cx),
            host: self.ceremonies.clone(),
            draft: self.draft.clone(),
        }
    }

    fn address_ctx(&self, cx: &mut Context<Self>) -> addresses::Ctx {
        let open = cx.weak_entity();
        let replace = cx.weak_entity();
        let slot = self.slot;
        addresses::Ctx {
            account_id: self.account_id.clone(),
            host: self.ceremonies.clone(),
            open: Rc::new(move |section, cx| {
                let _ = open.update(cx, |this, cx| this.open(section, cx));
            }),
            replace: Rc::new(move |section, cx| {
                let _ = replace.update(cx, |this, cx| this.replace(section, cx));
            }),
            upgrade: Rc::new(move |cx| {
                navigator(cx).update(cx, |nav, cx| {
                    nav.push(
                        Route::Account {
                            slot,
                            page: AccountPage::Lifecycle(LifecyclePage::BillingChoose),
                        },
                        cx,
                    )
                });
            }),
        }
    }

    fn title(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (crumb, parent, leaf) = match &self.section {
            SettingsSection::Address(id) => (
                m::settings_address_breadcrumb(),
                SettingsSection::Addresses,
                addresses::current(cx, &self.account_id)
                    .and_then(|view| view.row(id))
                    .map(|row| row.email),
            ),
            SettingsSection::Domain(id) => (
                m::settings_domains_wizard_all_domains(),
                SettingsSection::Domains,
                cx.global::<Services>()
                    .core()
                    .domains()
                    .domain(&self.account_id, id)
                    .map(|d| d.domain),
            ),
            SettingsSection::NewDomain => (
                m::settings_domains_wizard_all_domains(),
                SettingsSection::Domains,
                Some(m::settings_domains_add().to_owned()),
            ),
            _ => {
                let title = SharedString::from(label(&self.section));
                return div()
                    .id("settings-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(title.clone())
                    .child(title)
                    .into_any_element();
            }
        };
        let back = cx.weak_entity();
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .child(
                Link::new("settings-crumb", crumb)
                    .quiet()
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let parent = parent.clone();
                        let _ = back.update(cx, |this, cx| this.open(parent, cx));
                    }),
            )
            .when_some(leaf, |el, email| {
                let email = SharedString::from(email);
                el.child(
                    div()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child("/"),
                )
                .child(
                    div()
                        .id("settings-title")
                        .role(Role::Heading)
                        .aria_level(1)
                        .aria_label(email.clone())
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .child(email),
                )
            })
            .into_any_element()
    }

    fn email(&self, cx: &App) -> String {
        cx.global::<Services>()
            .core()
            .accounts()
            .list()
            .into_iter()
            .find(|r| r.account_id == self.account_id)
            .map(|r| r.email)
            .unwrap_or_default()
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &self.section {
            SettingsSection::Security => {
                let section = match &self.security {
                    Some(section) => section.clone(),
                    None => {
                        let ctx = self.security_ctx(cx);
                        let section = security::new(ctx, window, cx);
                        self.security = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Profile => {
                let section = match &self.profile {
                    Some(section) => section.clone(),
                    None => {
                        let ctx = profile::Ctx {
                            account_id: self.account_id.clone(),
                            email: self.email(cx),
                            draft: self.draft.clone(),
                            open_addresses: self.opener(SettingsSection::Addresses, cx),
                        };
                        let section = profile::new(ctx, window, cx);
                        self.profile = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Offline => {
                let section = match &self.offline {
                    Some(section) => section.clone(),
                    None => {
                        let section = offline_scope::new(self.account_id.clone(), cx);
                        self.offline = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Addresses => {
                let section = match &self.addresses {
                    Some(section) => section.clone(),
                    None => {
                        let section = addresses::new(self.address_ctx(cx), window, cx);
                        self.addresses = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Address(id) => {
                let id = id.clone();
                let section = match &self.address {
                    Some(section) if section.read(cx).is_for(&id) => section.clone(),
                    _ => {
                        let section = addresses::detail(self.address_ctx(cx), id, window, cx);
                        self.address = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Domains => {
                let section = match &self.domains {
                    Some(section) => section.clone(),
                    None => {
                        let section = domains::new(self.address_ctx(cx), window, cx);
                        self.domains = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::NewDomain => {
                let section = match &self.new_domain {
                    Some(section) => section.clone(),
                    None => {
                        let section = domains::new_domain(self.address_ctx(cx), window, cx);
                        self.new_domain = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Domain(id) => {
                let id = id.clone();
                let section = match &self.domain {
                    Some(section) if section.read(cx).is_for(&id) => section.clone(),
                    _ => {
                        let section = domains::wizard(self.address_ctx(cx), id, window, cx);
                        self.domain = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Account => {
                let section = match &self.account {
                    Some(section) => section.clone(),
                    None => {
                        let email = self.email(cx);
                        let section = account::new(self.address_ctx(cx), email, window, cx);
                        self.account = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Privacy => {
                let section = match &self.privacy {
                    Some(section) => section.clone(),
                    None => {
                        let ctx = self.security_ctx(cx);
                        let open = self.opener(SettingsSection::Blocked, cx);
                        let section = security::privacy::new(ctx, open, cx);
                        self.privacy = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Sending => {
                let section = match &self.sending {
                    Some(section) => section.clone(),
                    None => {
                        let ctx = mail::sending::Ctx {
                            account_id: self.account_id.clone(),
                            draft: self.draft.clone(),
                            open_addresses: self.opener(SettingsSection::Addresses, cx),
                        };
                        let section = mail::sending::new(ctx, window, cx);
                        self.sending = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Reading => {
                let section = match &self.reading {
                    Some(section) => section.clone(),
                    None => {
                        let section = mail::reading::new(self.draft.clone(), cx);
                        self.reading = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Blocked => {
                let section = match &self.blocked {
                    Some(section) => section.clone(),
                    None => {
                        let section = mail::blocked::new(self.account_id.clone(), window, cx);
                        self.blocked = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Collections => {
                let section = match &self.collections {
                    Some(section) => section.clone(),
                    None => {
                        let section = mail::collections::new(self.account_id.clone(), cx);
                        self.collections = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Import => {
                let section = match &self.import {
                    Some(section) => section.clone(),
                    None => {
                        let section = mail::import::new(self.account_id.clone(), cx);
                        self.import = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Search => {
                let section = match &self.search {
                    Some(section) => section.clone(),
                    None => {
                        let section = mail::search::new(self.account_id.clone(), cx);
                        self.search = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Notify => {
                let section = match &self.notify {
                    Some(section) => section.clone(),
                    None => {
                        let section = app::notify::new(window, cx);
                        self.notify = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Region => {
                let section = match &self.region {
                    Some(section) => section.clone(),
                    None => {
                        let section = app::region::new(self.draft.clone(), window, cx);
                        self.region = Some(section.clone());
                        section
                    }
                };
                section.into_any_element()
            }
            SettingsSection::Appearance => app::appearance::view(cx).into_any_element(),
            SettingsSection::About => app::about::view(&self.account_id, cx).into_any_element(),
        }
    }

    fn nav(
        &self,
        narrow: bool,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = nav_section(&self.section);
        let this = cx.weak_entity();
        let row = |item: data::Item| {
            let this = this.clone();
            let section = item.section.clone();
            NavRow::new(
                SharedString::from(format!("settings-nav-{}", label(&item.section))),
                item.icon,
                label(&item.section),
            )
            .active(item.section == current)
            .theme(theme)
            .on_click(move |_, _, cx| {
                let section = section.clone();
                let _ = this.update(cx, |this, cx| this.open(section, cx));
            })
        };
        let back = {
            let this = this.clone();
            Button::new("settings-back")
                .variant(Variant::Ghost)
                .size(Size::Sm)
                .icon(IconName::Back)
                .accessibility_label(m::settings_nav_back_to_inbox())
                .when(!narrow, |b| {
                    b.label(m::settings_nav_back_to_inbox()).block()
                })
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.back_to_mail(cx));
                })
        };
        if narrow {
            let items = groups().into_iter().enumerate().map(|(i, group)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .px(px(6.0))
                    .when(i > 0, |el| {
                        el.border_l_1()
                            .border_color(theme.color(ColorToken::BorderSoft))
                    })
                    .children(group.items.into_iter().map(&row))
            });
            return crate::chrome::drag("settings-nav-strip-bar", window, cx)
                .flex_none()
                .w_full()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .pl(px(10.0 + crate::chrome::leading()))
                .py(px(6.0))
                .when(crate::chrome::WINDOWS, |el| el.pr(px(0.0)).py(px(0.0)))
                .border_b_1()
                .border_color(theme.color(ColorToken::BorderSoft))
                .child(div().flex_none().occlude().child(back))
                .child(
                    div().flex_1().min_w_0().occlude().child(
                        ScrollArea::horizontal("settings-nav-strip")
                            .flex_1()
                            .min_w_0()
                            .content(|c| c.flex().items_center())
                            .theme(theme)
                            .children(items),
                    ),
                )
                .children(crate::chrome::controls(window, theme))
                .into_any_element();
        }
        let email = self.email(cx);
        let footer = div()
            .flex_none()
            .pt(px(12.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .font_family(FONT_SANS.name)
            .text_size(px(11.5 * FONT_SANS.size_adjust))
            .line_height(relative(1.5))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(Text::new("settings-nav-email".into(), email.into()));
        let group_view = |group: Group| {
            div()
                .id(SharedString::from(group.id.element_id()))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(9.0))
                        .pb(px(6.0))
                        .figures(10.0)
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "label".into(),
                            group.id.label().to_uppercase().into(),
                        )),
                )
                .children(group.items.into_iter().map(&row))
        };
        div()
            .id("settings-nav")
            .role(Role::Navigation)
            .aria_label(m::settings_nav_aria())
            .flex_none()
            .w(px(NAV_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .pt(px(if crate::chrome::MACOS { 0.0 } else { 20.0 }))
            .px(px(14.0))
            .pb(px(14.0))
            .border_r_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .when(crate::chrome::MACOS, |el| {
                el.child(
                    crate::chrome::drag("settings-nav-top", window, cx)
                        .flex_none()
                        .h(px(NAV_TOP))
                        .mx(px(-14.0)),
                )
            })
            .child(back)
            .child(
                ScrollArea::vertical("settings-nav-groups")
                    .flex_1()
                    .min_h_0()
                    .content(|c| c.flex().flex_col().gap(px(18.0)))
                    .theme(theme)
                    .children(groups().into_iter().map(group_view)),
            )
            .child(footer)
            .into_any_element()
    }

    fn status(&self, compact: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let state = self.draft.state();
        let text = |t: &'static str| {
            (!compact).then(|| Text::new("settings-autosave-text".into(), t.into()))
        };
        let row = div()
            .id("settings-autosave")
            .flex_none()
            .ml_auto()
            .flex()
            .items_center()
            .gap(px(7.0))
            .font_family(FONT_SANS.name)
            .text_size(px(12.5 * FONT_SANS.size_adjust));
        match state {
            SaveState::Idle => row.into_any_element(),
            SaveState::Saving => row
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Spinner::new(
                    "settings-autosave-spin",
                    13.0,
                    theme.color(ColorToken::FgMuted),
                ))
                .children(text(m::settings_autosave_saving()))
                .into_any_element(),
            SaveState::Saved => row
                .text_color(theme.color(ColorToken::Success700))
                .child(
                    Icon::hidden(IconName::Check)
                        .size(STATUS_ICON)
                        .color(theme.color(ColorToken::Success700)),
                )
                .children(text(m::settings_autosave_saved()))
                .into_any_element(),
            SaveState::Error => {
                let this = cx.weak_entity();
                row.text_color(theme.color(ColorToken::Danger700))
                    .child(
                        Icon::hidden(IconName::Error)
                            .size(STATUS_ICON)
                            .color(theme.color(ColorToken::Danger700)),
                    )
                    .children(text(m::settings_autosave_failed()))
                    .child(
                        Link::new("settings-autosave-retry", m::common_retry())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, _| this.retry());
                            }),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Drop for Settings {
    fn drop(&mut self) {
        self.flush();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let width = thelemail_ui::zoom::unzoom(window.viewport_size().width);
        let narrow = width <= NARROW;
        let compact = width <= COMPACT;
        let failures = self.draft.snapshot().failures;
        if failures > self.failures_seen {
            self.failures_seen = failures;
            window.defer(cx, |window, cx| {
                Toasts::push(window, cx, Toast::error(m::settings_save_failed()));
            });
        }
        let nav = self.nav(narrow, theme, window, cx);
        let status = self.status(compact, theme, cx);
        let body = self.body(window, cx);
        let title = self.title(theme, cx);
        let handle = self
            .scrolls
            .entry(self.section.clone())
            .or_default()
            .clone();
        let header = crate::chrome::drag("settings-header", window, cx)
            .flex_none()
            .min_h(px(if compact {
                HEADER_HEIGHT_COMPACT
            } else {
                HEADER_HEIGHT
            }))
            .px(px(if compact { 18.0 } else { CONTENT_PAD_X }))
            .flex()
            .items_center()
            .gap(px(12.0))
            .border_b_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .bg(theme.color(ColorToken::BgRaised))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(FONT_SANS.name)
                    .text_size(px(15.0 * FONT_SANS.size_adjust))
                    .font_weight(FontWeight(550.0))
                    .text_color(theme.color(ColorToken::FgStrong))
                    .child(title),
            )
            .child(div().flex_none().ml_auto().occlude().child(status))
            .when(crate::chrome::WINDOWS && !narrow, |el| {
                el.pr(px(0.0))
                    .children(crate::chrome::controls(window, theme))
            });
        let pad_x = if compact { 14.0 } else { CONTENT_PAD_X };
        let pad_top = if compact { 22.0 } else { CONTENT_PAD_TOP };
        let pad_bottom = if compact { 110.0 } else { CONTENT_PAD_BOTTOM };
        let scroll_id = SharedString::from(format!("settings-scroll-{:?}", self.section));
        let column = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(
                ScrollArea::vertical(scroll_id)
                    .flex_1()
                    .min_h_0()
                    .track(&handle)
                    .content(move |c| c.w_full().flex().justify_center().items_start())
                    .theme(theme)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(CONTENT_MAX))
                            .pt(px(pad_top))
                            .px(px(pad_x))
                            .pb(px(pad_bottom))
                            .child(body),
                    ),
            );
        div()
            .id("settings")
            .relative()
            .size_full()
            .flex()
            .when(narrow, |el| el.flex_col())
            .bg(theme.color(ColorToken::Bg))
            .text_color(theme.color(ColorToken::Fg))
            .child(nav)
            .child(column)
            .child(self.ceremonies.clone())
    }
}
