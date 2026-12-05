use gpui_kit::{App, IntoElement, ParentElement};
use thelemail_i18n::m;
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::ActiveTokens;

use crate::appearance::{self, CHOICES};
use crate::settings::page::page;

pub fn view(cx: &App) -> impl IntoElement {
    let theme = *cx.tokens();
    let options = CHOICES
        .into_iter()
        .map(|c| {
            SegmentOption::new(appearance::value(c), appearance::label(c)).icon(appearance::icon(c))
        })
        .collect();
    let card = SettingsCard::new("appearance-card")
        .title(m::settings_appearance_theme_title())
        .theme(theme)
        .child(
            SettingsRow::new("appearance-mode-row")
                .title(m::settings_appearance_colour_mode())
                .description(m::settings_appearance_colour_mode_desc())
                .control(
                    Segmented::new("appearance-mode", options)
                        .value(Some(appearance::value(theme.choice)))
                        .label(m::settings_appearance_colour_mode())
                        .theme(theme)
                        .on_change(|value, _, cx| {
                            if let Some(choice) = appearance::parse(&value) {
                                appearance::set(choice, cx);
                            }
                        }),
                )
                .theme(theme),
        );
    page(
        m::settings_appearance_desc(),
        vec![card.into_any_element()],
        theme,
    )
}
