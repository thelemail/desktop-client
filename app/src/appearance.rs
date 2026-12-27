use gpui_kit::App;
use thelemail_core::settings::Theme as Stored;
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::{Theme, ThemeChoice};

use crate::services::Services;

fn choice(stored: Stored) -> ThemeChoice {
    match stored {
        Stored::Light => ThemeChoice::Light,
        Stored::Dark => ThemeChoice::Dark,
        Stored::System => ThemeChoice::System,
    }
}

fn stored(choice: ThemeChoice) -> Stored {
    match choice {
        ThemeChoice::Light => Stored::Light,
        ThemeChoice::Dark => Stored::Dark,
        ThemeChoice::System => Stored::System,
    }
}

pub const CHOICES: [ThemeChoice; 3] = [ThemeChoice::Light, ThemeChoice::Dark, ThemeChoice::System];

pub fn icon(choice: ThemeChoice) -> IconName {
    match choice {
        ThemeChoice::Light => IconName::Light,
        ThemeChoice::Dark => IconName::Dark,
        ThemeChoice::System => IconName::System,
    }
}

pub fn label(choice: ThemeChoice) -> &'static str {
    match choice {
        ThemeChoice::Light => m::settings_theme_light(),
        ThemeChoice::Dark => m::settings_theme_dark(),
        ThemeChoice::System => m::settings_theme_system(),
    }
}

pub fn value(choice: ThemeChoice) -> &'static str {
    match choice {
        ThemeChoice::Light => "light",
        ThemeChoice::Dark => "dark",
        ThemeChoice::System => "auto",
    }
}

pub fn parse(value: &str) -> Option<ThemeChoice> {
    CHOICES.into_iter().find(|c| self::value(*c) == value)
}

pub fn init(cx: &mut App) {
    let saved = cx.global::<Services>().core().settings().theme();
    Theme::apply(choice(saved), cx);
    crate::display::refresh(cx);
    crate::zoom::init(cx);
}

pub fn set(next: ThemeChoice, cx: &mut App) {
    if cx.global::<Theme>().choice == next {
        return;
    }
    Theme::apply(next, cx);
    crate::menus::refresh(cx);
    let services = cx.global::<Services>();
    let core = services.core().clone();
    if core.settings().set_theme(stored(next)) {
        services.runtime().spawn_blocking(move || {
            if let Err(err) = core.settings().save() {
                tracing::warn!("appearance: saving the theme failed: {err}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_choice_round_trips() {
        for c in CHOICES {
            assert_eq!(parse(value(c)), Some(c));
            assert_eq!(choice(stored(c)), c);
        }
        assert_eq!(parse("sepia"), None);
    }
}
