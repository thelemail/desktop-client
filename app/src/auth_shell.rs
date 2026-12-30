use gpui_kit::{App, IntoElement, SharedString, Text};
use thelemail_i18n::{Locale, m};
use thelemail_ui::auth::{AuthShell, LanguageTrigger, SignedInStrip, switch_row};
use thelemail_ui::avatar::sender;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Align, DropdownMenu, MenuItem, Placement};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{Appearance, Theme, ThemeChoice};
use thelemail_ui::tokens::ColorToken;

use crate::language::{self, Language};
use crate::nav::navigator;
use crate::router::{AuthPage, Entry, Route};
use crate::services::Services;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch {
    pub lead: &'static str,
    pub label: &'static str,
    pub route: Route,
}

fn carried(entry: &Entry) -> Entry {
    Entry {
        add_account: entry.add_account,
        slot: None,
        redirect: entry.redirect.clone(),
    }
}

pub fn switch(page: &AuthPage) -> Option<Switch> {
    match page {
        AuthPage::Login(entry) => Some(Switch {
            lead: m::auth_switch_new_lead(),
            label: m::auth_switch_create(),
            route: Route::Auth(AuthPage::Register(carried(entry))),
        }),
        AuthPage::Register(entry) => Some(Switch {
            lead: m::auth_switch_have_lead(),
            label: m::auth_switch_sign_in(),
            route: Route::login(carried(entry)),
        }),
        AuthPage::Recover { .. } | AuthPage::OpenKit => Some(Switch {
            lead: m::auth_switch_remembered_lead(),
            label: m::auth_switch_sign_in(),
            route: Route::login(Entry::default()),
        }),
        _ => None,
    }
}

fn language_picker(theme: Theme, cx: &App) -> impl IntoElement {
    let active = cx.global::<Language>().active;
    let entries = Locale::ALL.into_iter().map(|locale| {
        MenuItem::new(locale.name())
            .radio(locale == active)
            .on_select(move |_, cx| language::set(Some(locale), cx))
            .into()
    });
    let name: SharedString = active.name().into();
    DropdownMenu::new("auth-language")
        .width(176.0)
        .align(Align::End)
        .placement(Placement::Top)
        .theme(theme)
        .entries(entries)
        .trigger(move |open, toggle, focus| {
            LanguageTrigger::new(
                "auth-language-trigger",
                name.clone(),
                m::language_picker_label(&name),
            )
            .open(open)
            .track_focus(&focus)
            .theme(theme)
            .on_click(move |_, window, cx| toggle(window, cx))
        })
}

fn theme_toggle(theme: Theme) -> Button {
    let (label, icon, next) = match theme.appearance {
        Appearance::Dark => (m::auth_theme_light(), IconName::Light, ThemeChoice::Light),
        Appearance::Light => (m::auth_theme_dark(), IconName::Dark, ThemeChoice::Dark),
    };
    Button::new("auth-theme")
        .ghost()
        .size(Size::IconSm)
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
        .theme(theme)
        .on_click(move |_, _, cx| crate::appearance::set(next, cx))
}

pub fn account_switch(page: &AuthPage, theme: Theme) -> Option<impl IntoElement + use<>> {
    let found = switch(page)?;
    let route = found.route;
    Some(switch_row(
        found.lead,
        Link::new("account-switch", found.label)
            .theme(theme)
            .on_click(move |_, _, cx| {
                let route = route.clone();
                navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
            }),
        &theme,
    ))
}

fn switches_above(page: &AuthPage) -> bool {
    match page {
        AuthPage::Login(entry) => entry.add_account,
        AuthPage::Recover { .. } | AuthPage::OpenKit => true,
        _ => false,
    }
}

pub fn bare(theme: Theme, cx: &mut App) -> AuthShell {
    AuthShell::new("auth-shell")
        .theme(theme)
        .tool(theme_toggle(theme))
        .tool(language_picker(theme, cx))
}

pub fn shell(page: &AuthPage, theme: Theme, cx: &mut App) -> AuthShell {
    let mut shell = bare(theme, cx);
    if let Some(found) = switch(page).filter(|_| switches_above(page)) {
        let route = found.route.clone();
        shell = shell.switch(
            found.lead,
            Button::new("auth-switch")
                .outline()
                .size(Size::Sm)
                .label(found.label)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let route = route.clone();
                    navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
                }),
        );
    }
    if shows_strip(page)
        && let Some(strip) = strip(theme, cx)
    {
        shell = shell.strip(strip);
    }
    shell
}

fn shows_strip(page: &AuthPage) -> bool {
    !matches!(page, AuthPage::Chooser { .. } | AuthPage::Register(_))
}

fn strip(theme: Theme, cx: &mut App) -> Option<SignedInStrip> {
    let core = cx.global::<Services>().core().clone();
    let unlocked = core.keystore().status().accounts;
    let mut known: Vec<_> = core
        .accounts()
        .list()
        .into_iter()
        .filter(|r| {
            unlocked.iter().any(|a| a.account_id == r.account_id)
                && !core.auth().is_lost(&r.account_id)
        })
        .collect();
    known.sort_by_key(|r| std::cmp::Reverse(r.last_active_at));
    let strip = match known.as_slice() {
        [] => return None,
        [only] => {
            let profile = core.account().profile(&only.account_id);
            let me = profile.data();
            let name = me
                .map(|m| m.full_name.trim().to_owned())
                .unwrap_or_default();
            let who = sender(&name, &only.email, None);
            let avatar = crate::avatars::own_avatar(
                cx,
                "auth-strip-avatar",
                &only.account_id,
                me.and_then(|m| m.avatar_path.as_deref()),
                &who,
            )
            .size(32.0)
            .tones(ColorToken::Pine100, ColorToken::Pine700)
            .theme(theme);
            let route = Route::inbox(only.slot);
            SignedInStrip::new(
                "auth-strip",
                Spans::new(&m::auth_signed_in_as(&only.email)).text("auth-strip-text", &theme),
                m::auth_signed_in_open_mailbox(),
            )
            .avatar(avatar)
            .on_click(move |_, _, cx| {
                let route = route.clone();
                navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
            })
        }
        many => SignedInStrip::new(
            "auth-strip",
            Text::new(
                "auth-strip-text".into(),
                m::auth_signed_in_count(many.len() as u64).into(),
            ),
            m::auth_signed_in_choose_account(),
        )
        .on_click(|_, _, cx| {
            navigator(cx).update(cx, |nav, cx| nav.push(Route::chooser(), cx));
        }),
    };
    Some(strip.theme(theme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_offers_create_and_keeps_the_add_account_context() {
        let entry = Entry {
            add_account: true,
            slot: Some(3),
            redirect: Some("/u/3/settings".into()),
        };
        let found = switch(&AuthPage::Login(entry)).expect("switch");
        assert_eq!(
            found.route,
            Route::Auth(AuthPage::Register(Entry {
                add_account: true,
                slot: None,
                redirect: Some("/u/3/settings".into()),
            }))
        );
    }

    #[test]
    fn register_and_recover_lead_back_to_sign_in() {
        let register = switch(&AuthPage::Register(Entry::default())).expect("switch");
        assert_eq!(register.route, Route::login(Entry::default()));
        let recover = switch(&AuthPage::Recover { email: None }).expect("switch");
        assert_eq!(recover.route, Route::login(Entry::default()));
    }

    #[test]
    fn the_strip_stays_off_the_chooser_and_register() {
        assert!(!shows_strip(&AuthPage::Chooser { redirect: None }));
        assert!(!shows_strip(&AuthPage::Register(Entry::default())));
        assert!(shows_strip(&AuthPage::Login(Entry::default())));
        assert!(shows_strip(&AuthPage::Recover { email: None }));
    }

    #[test]
    fn the_chooser_has_no_switch() {
        assert!(switch(&AuthPage::Chooser { redirect: None }).is_none());
    }
}
