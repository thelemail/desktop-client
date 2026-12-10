use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, ElementId, IntoElement, ParentElement, SharedString, Styled, Text, div};
use thelemail_core::updates::Status;
use thelemail_i18n::relative::format_moment;
use thelemail_i18n::{DateStyle, m};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_MONO};
use thelemail_ui::zoom::px;

use crate::services::Services;
use crate::settings::page::page;
use crate::updater::{self, Phase, Snapshot};

const WINDOWS: bool = cfg!(windows);

fn summary(status: &Status, phase: Phase, style: &DateStyle) -> String {
    match phase {
        Phase::Checking => return m::settings_about_checking().to_owned(),
        Phase::Installing => return m::settings_about_installing().to_owned(),
        Phase::Idle | Phase::Failed(_) => {}
    }
    if let Some(available) = &status.available {
        return if status.snoozed {
            m::settings_about_available_later(&available.version)
        } else {
            m::settings_about_available(&available.version)
        };
    }
    match status.last_check {
        Some(at) => m::settings_about_latest(format_moment(at.saturating_mul(1000), style)),
        None => m::settings_about_not_checked().to_owned(),
    }
}

fn notes(status: &Status, phase: Phase) -> Vec<String> {
    let mut out = Vec::new();
    match (phase, status.last_failure.as_deref()) {
        (Phase::Failed(code), _) => out.push(updater::problem(code).to_owned()),
        (_, Some(code)) => out.push(m::settings_about_last_failure(updater::problem(code))),
        _ => {}
    }
    if let Some(code) = status.blocked {
        let text = updater::problem(code).to_owned();
        if !out.contains(&text) {
            out.push(text);
        }
    }
    out
}

fn installable(status: &Status, phase: Phase) -> bool {
    status.available.is_some() && status.blocked.is_none() && phase != Phase::Installing
}

pub fn view(account_id: &str, cx: &App) -> impl IntoElement {
    let theme = *cx.tokens();
    let style = cx
        .global::<Services>()
        .core()
        .account()
        .date_style(account_id);
    let Some(Snapshot {
        status,
        phase,
        notes_open,
        ..
    }) = updater::snapshot(cx)
    else {
        return page(m::settings_about_desc(), Vec::new(), theme);
    };
    let busy = matches!(phase, Phase::Checking | Phase::Installing);
    let release_notes = status
        .available
        .as_ref()
        .and_then(|a| a.notes.clone())
        .filter(|_| phase != Phase::Installing);
    let text = |i: usize, s: String, tone: ColorToken| {
        div().text_color(theme.color(tone)).child(Text::new(
            ElementId::Name(format!("about-note-{i}").into()),
            s.into(),
        ))
    };
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .pt(px(6.0))
        .child(
            Button::new("about-check")
                .size(Size::Sm)
                .label(m::settings_about_check())
                .disabled(busy)
                .theme(theme)
                .on_click(|_, _, cx| updater::check_now(cx)),
        )
        .when(release_notes.is_some(), |el| {
            el.child(
                Button::new("about-notes")
                    .size(Size::Sm)
                    .label(m::settings_about_release_notes())
                    .expanded(notes_open)
                    .theme(theme)
                    .on_click(|_, _, cx| updater::toggle_notes(cx)),
            )
        })
        .when(installable(&status, phase), |el| {
            let version = status
                .available
                .as_ref()
                .map(|a| a.version.clone())
                .unwrap_or_default();
            el.child(
                Button::new("about-install")
                    .primary()
                    .size(Size::Sm)
                    .label(m::settings_about_install())
                    .theme(theme)
                    .on_click(move |_, _, cx| updater::install(version.clone(), cx)),
            )
        })
        .when(
            status.available.is_some() && status.blocked.is_some(),
            |el| {
                el.child(
                    Button::new("about-download")
                        .tonal()
                        .size(Size::Sm)
                        .label(m::desktop_update_download())
                        .theme(theme)
                        .on_click(|_, _, _| crate::mail::open_latest_release()),
                )
            },
        );
    let updates = SettingsRow::new("about-updates-row")
        .title(m::settings_about_updates())
        .description(summary(&status, phase, &style))
        .children(
            notes(&status, phase)
                .into_iter()
                .enumerate()
                .map(|(i, note)| text(i, note, ColorToken::Warning700)),
        )
        .child(buttons)
        .theme(theme);
    let card = SettingsCard::new("about-card")
        .title(if WINDOWS {
            m::desktop_about_windows_title()
        } else {
            m::settings_about_mac_title()
        })
        .theme(theme)
        .child(
            SettingsRow::new("about-version-row")
                .title(m::settings_about_version())
                .control(
                    div()
                        .font_family(FONT_MONO.name)
                        .text_size(px(13.0 * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "about-version".into(),
                            SharedString::from(status.current_version.clone()),
                        )),
                )
                .theme(theme),
        )
        .child(updates)
        .when_some(release_notes.filter(|_| notes_open), |card, notes| {
            card.child(updater::notes_panel(notes, theme))
        });
    let how = SettingsCard::new("about-how-card")
        .title(m::settings_about_how_title())
        .theme(theme)
        .child(
            SettingsRow::new("about-how-row")
                .description(if WINDOWS {
                    m::desktop_about_how_desc_windows()
                } else {
                    m::settings_about_how_desc()
                })
                .theme(theme),
        );
    page(
        m::settings_about_desc(),
        vec![card.into_any_element(), how.into_any_element()],
        theme,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use thelemail_core::updates::Available;
    use thelemail_i18n::{DateFormat, TimeFormat};

    fn status() -> Status {
        Status {
            current_version: "0.25.0".to_owned(),
            available: None,
            snoozed: false,
            last_check: None,
            last_failure: None,
            installing: false,
            blocked: None,
            releases_url: String::new(),
            check_stalled: false,
            manifest_refused: None,
        }
    }

    fn offer(version: &str) -> Option<Available> {
        Some(Available {
            version: version.to_owned(),
            notes: None,
            published_at: None,
            release_url: String::new(),
        })
    }

    #[test]
    fn summary_follows_the_web_order() {
        let mut style = DateStyle::current(DateFormat::Dmy, TimeFormat::H24);
        style.time_zone = jiff::tz::TimeZone::UTC;
        let mut s = status();
        assert_eq!(
            summary(&s, Phase::Idle, &style),
            m::settings_about_not_checked()
        );
        s.last_check = Some(1_796_039_600);
        assert_eq!(
            summary(&s, Phase::Idle, &style),
            m::settings_about_latest(format_moment(1_796_039_600_000, &style))
        );
        s.available = offer("0.26.0");
        assert_eq!(
            summary(&s, Phase::Idle, &style),
            m::settings_about_available("0.26.0")
        );
        s.snoozed = true;
        assert_eq!(
            summary(&s, Phase::Failed("verify"), &style),
            m::settings_about_available_later("0.26.0")
        );
        assert_eq!(
            summary(&s, Phase::Installing, &style),
            m::settings_about_installing()
        );
        assert_eq!(
            summary(&s, Phase::Checking, &style),
            m::settings_about_checking()
        );
    }

    #[test]
    fn notes_name_the_failure_and_the_blocker() {
        let mut s = status();
        assert!(notes(&s, Phase::Idle).is_empty());
        s.last_failure = Some("download".to_owned());
        assert_eq!(
            notes(&s, Phase::Idle),
            [m::settings_about_last_failure(updater::problem("download"))]
        );
        assert_eq!(
            notes(&s, Phase::Failed("verify")),
            [updater::problem("verify")]
        );
        s.last_failure = None;
        s.blocked = Some("translocated");
        assert_eq!(notes(&s, Phase::Idle), [updater::problem("translocated")]);
        assert_eq!(
            notes(&s, Phase::Failed("translocated")),
            [updater::problem("translocated")]
        );
    }

    #[test]
    fn install_needs_an_unblocked_offer() {
        let mut s = status();
        assert!(!installable(&s, Phase::Idle));
        s.available = offer("0.26.0");
        assert!(installable(&s, Phase::Idle));
        assert!(!installable(&s, Phase::Installing));
        s.blocked = Some("read-only");
        assert!(!installable(&s, Phase::Idle));
    }
}
