use gpui_kit::{App, IntoElement, SharedString};
use thelemail_i18n::{Locale, m};
use thelemail_ui::auth::AuthShell;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Align, DropdownMenu, MenuItem, Placement};
use thelemail_ui::theme::Theme;

use crate::language::{self, Language};
use crate::nav::navigator;
use crate::router::{AuthPage, Entry, Route};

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
        AuthPage::Recover => Some(Switch {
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
            Button::new("auth-language-trigger")
                .ghost()
                .size(Size::Sm)
                .track_focus(&focus)
                .icon(IconName::Language)
                .label(name.clone())
                .trailing(IconName::ChevronDown)
                .expanded(open)
                .accessibility_label(m::language_picker_label(&name))
                .theme(theme)
                .on_click(move |_, window, cx| toggle(window, cx))
        })
}

pub fn shell(page: &AuthPage, theme: Theme, cx: &App) -> AuthShell {
    let mut shell = AuthShell::new("auth-shell")
        .theme(theme)
        .language(language_picker(theme, cx));
    if let Some(found) = switch(page) {
        let route = found.route.clone();
        shell = shell.switch(
            found.lead,
            Button::new("auth-switch")
                .tonal()
                .label(found.label)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let route = route.clone();
                    navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
                }),
        );
    }
    shell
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
        let recover = switch(&AuthPage::Recover).expect("switch");
        assert_eq!(recover.route, Route::login(Entry::default()));
    }

    #[test]
    fn the_chooser_has_no_switch() {
        assert!(switch(&AuthPage::Chooser { redirect: None }).is_none());
    }
}
