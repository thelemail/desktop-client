use std::collections::HashMap;

use gpui_kit::base::{Align, Placement};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use thelemail_core::api::session;
use thelemail_core::readiness::{self, AccountState, Readiness};
use thelemail_core::{CoreEvent, account, counts};
use thelemail_i18n::m;
use thelemail_ui::avatar::{palette_slot, sender};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{DropdownMenu, MenuEntry, MenuItem};
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::{ActiveTokens, Theme, ThemeChoice};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL_COMPACT, RADIUS_PILL};

use crate::bridge::{Hub, HubEvent};
use crate::gate::gate;
use crate::nav::navigator;
use crate::router::{AccountPage, Entry, Route, SettingsSection};
use crate::services::Services;

const MENU_WIDTH: f32 = 320.0;
const TRIGGER_AVATAR: f32 = 28.0;
const ROW_AVATAR: f32 = 34.0;
const SYNC_SPINNER: f32 = 22.0;
const UNREAD_CAP: u64 = 99;

#[derive(Debug, Clone)]
struct Row {
    account_id: String,
    slot: u8,
    email: String,
    name: Option<String>,
    avatar_path: Option<String>,
    current: bool,
    readiness: Readiness,
    unread: u64,
}

pub struct AccountSwitcher {
    states: HashMap<String, AccountState>,
    two_factor: Option<bool>,
    _events: Subscription,
}

pub fn new(cx: &mut App) -> Entity<AccountSwitcher> {
    cx.new(AccountSwitcher::new)
}

impl AccountSwitcher {
    fn new(cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this, _, event, cx| {
            let HubEvent::Core(event) = event else {
                return;
            };
            match event {
                CoreEvent::MirrorChanged {
                    account_id,
                    arrived,
                } if *arrived > 0 && !this.is_current(account_id, cx) => {
                    this.recount(account_id.clone(), cx);
                }
                CoreEvent::ReadinessChanged { .. }
                | CoreEvent::CountsChanged { .. }
                | CoreEvent::Keystore(_)
                | CoreEvent::SessionLost { .. }
                | CoreEvent::ProfileChanged { .. }
                | CoreEvent::AvatarsChanged { .. } => this.refresh(cx),
                _ => {}
            }
        });
        let mut switcher = Self {
            states: HashMap::new(),
            two_factor: None,
            _events: events,
        };
        switcher.refresh(cx);
        switcher
    }

    fn is_current(&self, account_id: &str, cx: &App) -> bool {
        gate(cx).read(cx).active() == Some(account_id)
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        cx.spawn(async move |this, cx| {
            let Ok(states) = runtime
                .spawn_blocking(move || readiness::states(&core))
                .await
            else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.states = states
                    .into_iter()
                    .map(|s| (s.account_id.clone(), s))
                    .collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn probe(&mut self, ids: Vec<String>, force: bool, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let core = cx.global::<Services>().core().clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { readiness::probe(&core, ids, force).await });
    }

    fn recount(&mut self, account_id: String, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { counts::load(&core, &account_id).await });
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let active = gate(cx).read(cx).active().map(str::to_string);
        let records = core.accounts().list();
        let others: Vec<String> = records
            .iter()
            .map(|r| r.account_id.clone())
            .filter(|id| Some(id) != active.as_ref())
            .collect();
        self.probe(others, false, cx);
        for record in &records {
            if core.account().profile(&record.account_id).data().is_none() {
                let core = core.clone();
                let id = record.account_id.clone();
                runtime.spawn(async move { account::load_profile(&core, &id).await });
            }
        }
        let Some(active) = active else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let asked = active.clone();
            let status = runtime
                .spawn(async move { session::two_factor_status(core.api(), &asked).await })
                .await;
            let Ok(Ok(status)) = status else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.is_current(&active, cx) {
                    this.two_factor = Some(status.enabled);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let core = cx.global::<Services>().core();
        let active = gate(cx).read(cx).active().map(str::to_string);
        let mut rows: Vec<Row> = core
            .accounts()
            .list()
            .into_iter()
            .map(|record| {
                let profile = core.account().profile(&record.account_id);
                let me = profile.data();
                let name = me
                    .map(|me| me.full_name.trim().to_string())
                    .filter(|name| !name.is_empty() && *name != record.email);
                let current = active.as_deref() == Some(record.account_id.as_str());
                let state = self.states.get(&record.account_id);
                Row {
                    avatar_path: me.and_then(|me| me.avatar_path.clone()),
                    name,
                    current,
                    readiness: if current {
                        Readiness::Ready
                    } else {
                        state.map_or(Readiness::Syncing, |s| s.readiness)
                    },
                    unread: state.and_then(|s| s.counts.as_ref()).map_or(0, |c| c.inbox),
                    slot: record.slot,
                    email: record.email,
                    account_id: record.account_id,
                }
            })
            .collect();
        rows.sort_by_key(|r| !r.current);
        rows
    }
}

fn state_label(readiness: Readiness) -> &'static str {
    match readiness {
        Readiness::Syncing => m::mail_acct_state_syncing(),
        Readiness::Locked => m::mail_acct_state_locked(),
        Readiness::Expired => m::mail_acct_state_expired(),
        Readiness::Unavailable => m::mail_acct_state_unavailable(),
        Readiness::Ready => m::mail_acct_state_ready(),
    }
}

fn action_label(readiness: Readiness) -> Option<&'static str> {
    match readiness {
        Readiness::Locked => Some(m::mail_acct_action_unlock()),
        Readiness::Expired => Some(m::mail_acct_action_sign_in()),
        Readiness::Unavailable => Some(m::mail_acct_action_retry()),
        _ => None,
    }
}

fn state_color(readiness: Readiness) -> ColorToken {
    match readiness {
        Readiness::Locked | Readiness::Expired => ColorToken::Warning700,
        Readiness::Unavailable => ColorToken::Danger700,
        Readiness::Syncing => ColorToken::FgFaint,
        Readiness::Ready => ColorToken::FgMuted,
    }
}

fn unread_text(unread: u64) -> String {
    if unread > UNREAD_CAP {
        format!("{UNREAD_CAP}+")
    } else {
        unread.to_string()
    }
}

fn row_label(row: &Row) -> String {
    let state: String = if row.current {
        m::mail_acct_state_current().to_string()
    } else if row.readiness == Readiness::Ready && row.unread > 0 {
        m::mail_acct_unread(row.unread)
    } else {
        state_label(row.readiness).to_string()
    };
    let action = (!row.current)
        .then(|| action_label(row.readiness))
        .flatten();
    match (&row.name, action) {
        (Some(name), Some(action)) => {
            m::mail_acct_row_action_label(action, name, &row.email, state)
        }
        (Some(name), None) => m::mail_acct_row_label(name, &row.email, state),
        (None, Some(action)) => m::mail_acct_row_action_label_bare(action, &row.email, state),
        (None, None) => m::mail_acct_row_label_bare(&row.email, state),
    }
}

fn address_parts(address: &str) -> Vec<String> {
    match address.rfind('@') {
        Some(at) if at > 0 => vec![address[..at].to_string(), address[at..].to_string()],
        _ => vec![address.to_string()],
    }
}

fn next_theme(choice: ThemeChoice) -> ThemeChoice {
    match choice {
        ThemeChoice::Light => ThemeChoice::Dark,
        ThemeChoice::Dark => ThemeChoice::System,
        ThemeChoice::System => ThemeChoice::Light,
    }
}

fn choose(row: &Row, cx: &mut App) {
    if row.current {
        return;
    }
    match row.readiness {
        Readiness::Unavailable => {
            let core = cx.global::<Services>().core().clone();
            let id = row.account_id.clone();
            cx.global::<Services>()
                .runtime()
                .spawn(async move { readiness::probe(&core, vec![id], true).await });
        }
        Readiness::Locked | Readiness::Expired => {
            let nav = navigator(cx);
            let inbox = nav.read(cx).mail_route(row.slot).path();
            let route = Route::login(Entry::for_slot(row.slot, Some(inbox)));
            nav.update(cx, |nav, cx| nav.push(route, cx));
        }
        Readiness::Ready | Readiness::Syncing => {
            let id = row.account_id.clone();
            gate(cx).update(cx, |gate, cx| gate.switch_to(&id, cx));
        }
    }
}

fn open_settings(section: SettingsSection, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| {
        nav.open_account_page(AccountPage::Settings(section), cx)
    });
}

fn push(route: Route, cx: &mut App) {
    navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
}

impl AccountSwitcher {
    fn account_row(&self, index: usize, row: &Row, cx: &mut App) -> MenuEntry {
        let mut who = sender(row.name.as_deref().unwrap_or_default(), &row.email, None);
        who.slot = palette_slot(&row.account_id);
        let avatar = crate::avatars::own_avatar(
            cx,
            ("switcher-row-avatar", index),
            &row.account_id,
            row.avatar_path.as_deref(),
            &who,
        )
        .size(ROW_AVATAR);
        let body_row = row.clone();
        let target = row.clone();
        let item = MenuItem::new(row_label(row)).selected(row.current);
        let item = if row.readiness == Readiness::Unavailable && !row.current {
            item.keep_open()
        } else {
            item
        };
        item.on_select(move |_, cx| choose(&target, cx))
            .body(move |highlighted, theme| {
                account_body(&body_row, avatar.clone().theme(*theme), highlighted, theme)
            })
            .into()
    }

    fn entries(&self, theme: Theme, cx: &mut App) -> Vec<MenuEntry> {
        let rows = self.rows(cx);
        let several = rows.len() > 1;
        let mut entries = vec![MenuEntry::label(m::mail_acct_accounts())];
        for (index, row) in rows.iter().enumerate() {
            entries.push(self.account_row(index, row, cx));
        }
        entries.push(
            MenuItem::new(m::mail_acct_add())
                .icon(IconName::Plus)
                .on_select(|_, cx| push(Route::login(Entry::add_account(None)), cx))
                .into(),
        );
        if several {
            entries.push(
                MenuItem::new(m::mail_acct_manage())
                    .icon(IconName::UserGroup)
                    .on_select(|_, cx| push(Route::chooser(), cx))
                    .into(),
            );
        }
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuItem::new(m::mail_acct_profile())
                .icon(IconName::User)
                .on_select(|_, cx| open_settings(SettingsSection::Profile, cx))
                .into(),
        );
        let security = MenuItem::new(m::mail_acct_security())
            .icon(IconName::ShieldCheck)
            .on_select(|_, cx| open_settings(SettingsSection::Security, cx));
        entries.push(
            match self.two_factor {
                Some(true) => security.meta(m::mail_acct_2fa_on()),
                Some(false) => security.meta(m::mail_acct_2fa_off()),
                None => security,
            }
            .into(),
        );
        entries.push(
            MenuItem::new(m::mail_acct_aliases())
                .icon(IconName::At)
                .on_select(|_, cx| open_settings(SettingsSection::Addresses, cx))
                .into(),
        );
        entries.push(
            MenuItem::new(m::mail_acct_settings())
                .icon(IconName::Gear)
                .on_select(|_, cx| open_settings(SettingsSection::Profile, cx))
                .into(),
        );
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuItem::new(m::mail_acct_appearance())
                .icon(crate::appearance::icon(theme.choice))
                .meta(crate::appearance::label(theme.choice))
                .keep_open()
                .on_select(|_, cx| {
                    let choice = cx.tokens().choice;
                    crate::appearance::set(next_theme(choice), cx);
                })
                .into(),
        );
        entries.push(MenuEntry::Separator);
        entries.push(
            MenuItem::new(m::mail_acct_sign_out())
                .icon(IconName::ArrowRightFromBracket)
                .danger()
                .on_select(|_, cx| gate(cx).update(cx, |gate, cx| gate.sign_out(cx)))
                .into(),
        );
        if several {
            entries.push(
                MenuItem::new(m::mail_acct_sign_out_all())
                    .icon(IconName::ArrowRightFromBracket)
                    .danger()
                    .on_select(|_, cx| gate(cx).update(cx, |gate, cx| gate.sign_out_all(cx)))
                    .into(),
            );
        }
        entries
    }
}

fn account_body(
    row: &Row,
    avatar: thelemail_ui::avatar::Avatar,
    highlighted: bool,
    theme: &Theme,
) -> AnyElement {
    let action = (!row.current)
        .then(|| action_label(row.readiness))
        .flatten();
    let named = row.name.is_some();
    let side: Option<AnyElement> = if row.current {
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .flex_none()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(RADIUS_PILL))
                .bg(theme.color(ColorToken::Pine100))
                .text_color(theme.color(ColorToken::Pine700))
                .text_size(px(11.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    Icon::hidden(IconName::Check)
                        .size(13.0)
                        .color(ColorToken::Pine700),
                )
                .child(m::mail_acct_current())
                .into_any_element(),
        )
    } else if let Some(action) = action {
        Some(
            div()
                .flex_none()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(RADIUS_CONTROL_COMPACT))
                .border_1()
                .border_color(theme.color(if highlighted {
                    ColorToken::Pine600
                } else {
                    ColorToken::BorderStrong
                }))
                .bg(theme.color(ColorToken::Surface))
                .text_color(theme.color(if highlighted {
                    ColorToken::Pine700
                } else {
                    ColorToken::FgStrong
                }))
                .text_size(px(12.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(action)
                .into_any_element(),
        )
    } else if matches!(row.readiness, Readiness::Ready | Readiness::Syncing) {
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .flex_none()
                .when(row.unread > 0, |el| {
                    el.child(
                        div()
                            .text_size(px(11.5 * FONT_SANS.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .whitespace_nowrap()
                            .child(m::mail_acct_unread(unread_text(row.unread))),
                    )
                })
                .child(
                    Icon::hidden(IconName::ChevronRight)
                        .size(15.0)
                        .color(if highlighted {
                            ColorToken::Pine600
                        } else {
                            ColorToken::FgFaint
                        }),
                )
                .into_any_element(),
        )
    } else {
        None
    };
    let address = div()
        .flex()
        .flex_wrap()
        .when(named, |el| {
            el.font_family(FONT_MONO.name)
                .text_size(px(11.5 * FONT_MONO.size_adjust))
                .line_height(px(11.5 * 1.35))
                .text_color(theme.color(ColorToken::FgMuted))
        })
        .when(!named, |el| {
            el.text_size(px(13.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.color(ColorToken::FgStrong))
        })
        .children(address_parts(&row.email).into_iter().map(|part| {
            div()
                .max_w_full()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(part)
        }));
    div()
        .flex()
        .items_center()
        .gap(px(11.0))
        .flex_1()
        .min_w_0()
        .py(px(6.0))
        .map(|el| {
            if !row.current && row.readiness == Readiness::Syncing {
                el.child(
                    div()
                        .flex_none()
                        .size(px(ROW_AVATAR))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Spinner::new(
                                SharedString::from(format!("switcher-sync-{}", row.account_id)),
                                SYNC_SPINNER,
                                theme.color(ColorToken::FgMuted),
                            )
                            .ring(theme.color(ColorToken::BorderSoft)),
                        ),
                )
            } else {
                el.child(avatar)
            }
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .flex_1()
                .min_w_0()
                .when_some(row.name.clone(), |el, name| {
                    el.child(
                        div()
                            .truncate()
                            .text_size(px(13.5 * FONT_SANS.size_adjust))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(name),
                    )
                })
                .child(address)
                .when(
                    !row.current && !matches!(row.readiness, Readiness::Ready | Readiness::Syncing),
                    |el| {
                        el.child(
                            div()
                                .mt(px(1.0))
                                .text_size(px(11.5 * FONT_SANS.size_adjust))
                                .text_color(theme.color(state_color(row.readiness)))
                                .child(state_label(row.readiness)),
                        )
                    },
                ),
        )
        .children(side)
        .into_any_element()
}

impl Render for AccountSwitcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let rows = self.rows(cx);
        let Some(current) = rows.iter().find(|r| r.current).cloned() else {
            return div().into_any_element();
        };
        let background_unread = rows
            .iter()
            .any(|r| !r.current && r.readiness == Readiness::Ready && r.unread > 0);
        let display: SharedString = current
            .name
            .clone()
            .unwrap_or_else(|| current.email.clone())
            .into();
        let who = sender(
            current.name.as_deref().unwrap_or_default(),
            &current.email,
            None,
        );
        let avatar = crate::avatars::own_avatar(
            cx,
            "switcher-avatar",
            &current.account_id,
            current.avatar_path.as_deref(),
            &who,
        )
        .size(TRIGGER_AVATAR)
        .tones(ColorToken::Pine100, ColorToken::Pine700)
        .theme(theme);
        let entries = self.entries(theme, cx);
        let this = cx.entity().downgrade();
        let email: SharedString = current.email.clone().into();
        DropdownMenu::new("account-switcher")
            .width(MENU_WIDTH)
            .placement(Placement::Top)
            .align(Align::Start)
            .theme(theme)
            .entries(entries)
            .on_toggle(move |open, _, cx| {
                if open {
                    this.update(cx, |this, cx| this.prepare(cx)).ok();
                }
            })
            .trigger(move |open, toggle, focus| {
                let key_toggle = toggle.clone();
                div()
                    .id("account-switcher-trigger")
                    .track_focus(&focus.tab_index(0))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL_COMPACT))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.color(ColorToken::BgSunken)))
                    .role(Role::Button)
                    .aria_label(m::mail_acct_accounts())
                    .aria_expanded(open)
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .on_key_down(move |event, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            key_toggle(window, cx);
                        }
                    })
                    .child(div().relative().flex_none().child(avatar).when(
                        background_unread,
                        |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(-1.0))
                                    .right(px(-1.0))
                                    .size(px(9.0))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(theme.color(ColorToken::BgRaised))
                                    .bg(theme.color(ColorToken::Danger500)),
                            )
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.5 * FONT_SANS.size_adjust))
                                    .font_weight(FontWeight(550.0))
                                    .line_height(px(12.5 * 1.25))
                                    .text_color(theme.color(ColorToken::FgStrong))
                                    .child(display),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(FONT_MONO.name)
                                    .text_size(px(10.5 * FONT_MONO.size_adjust))
                                    .text_color(theme.color(ColorToken::FgFaint))
                                    .child(email),
                            ),
                    )
                    .child(
                        div().flex_none().child(
                            Icon::hidden(if open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .size(15.0)
                            .color(ColorToken::FgFaint),
                        ),
                    )
            })
            .into_any_element()
    }
}
