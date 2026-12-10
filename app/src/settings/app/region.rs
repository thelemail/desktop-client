use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Text, Window, div,
};
use jiff::civil::date;
use jiff::tz::TimeZone;
use thelemail_core::account::draft::{Draft, Edit, Server};
use thelemail_core::account::settings::Localization;
use thelemail_i18n::dates::format_date_long;
use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat, m};
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::field::{Select, SelectChanged, SelectOption};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO};

use crate::language::{self, Language};
use crate::settings::page::{page, reload, set};

const SELECT_WIDTH: f32 = 220.0;
const AUTO: &str = "auto";
const DATE_FORMATS: [DateFormat; 3] = [DateFormat::Dmy, DateFormat::Mdy, DateFormat::Iso];

fn language_options() -> Vec<SelectOption> {
    std::iter::once(SelectOption::new(AUTO, m::settings_region_language_auto()))
        .chain(
            Locale::ALL
                .into_iter()
                .map(|l| SelectOption::new(l.code(), l.name())),
        )
        .collect()
}

fn language_value(choice: Option<Locale>) -> &'static str {
    choice.map_or(AUTO, Locale::code)
}

fn date_value(format: DateFormat) -> &'static str {
    match format {
        DateFormat::Dmy => "dmy",
        DateFormat::Mdy => "mdy",
        DateFormat::Iso => "iso",
    }
}

fn date_of(value: &str) -> Option<DateFormat> {
    DATE_FORMATS.into_iter().find(|f| date_value(*f) == value)
}

fn time_value(format: TimeFormat) -> &'static str {
    match format {
        TimeFormat::H24 => "24",
        TimeFormat::H12 => "12",
    }
}

fn time_of(value: &str) -> Option<TimeFormat> {
    [TimeFormat::H24, TimeFormat::H12]
        .into_iter()
        .find(|f| time_value(*f) == value)
}

fn sample_label(format: DateFormat, zone: &TimeZone) -> String {
    let noon = date(2026, 12, 31).at(12, 0, 0, 0);
    let Ok(at) = zone.to_ambiguous_timestamp(noon).compatible() else {
        return date_value(format).to_owned();
    };
    let mut style = DateStyle::current(format, TimeFormat::H24);
    style.time_zone = zone.clone();
    format_date_long(at.as_millisecond(), &style)
}

fn zone_name(zone: &TimeZone) -> String {
    zone.iana_name().unwrap_or("UTC").to_owned()
}

pub struct Region {
    draft: Arc<Draft>,
    language: Entity<Select>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(draft: Arc<Draft>, window: &mut Window, cx: &mut App) -> Entity<Region> {
    cx.new(|cx| Region::new(draft, window, cx))
}

impl Region {
    fn new(draft: Arc<Draft>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let language = cx.new(|cx| {
            let mut select = Select::new("region-language", language_options(), cx)
                .label(m::settings_region_language());
            select.set_selected_value(language_value(cx.global::<Language>().choice), cx);
            select
        });
        let changed = cx.subscribe(&language, |_, _, event: &SelectChanged, cx| {
            let choice = Locale::parse(&event.value);
            if choice.is_some() || event.value.as_ref() == AUTO {
                language::set(choice, cx);
            }
        });
        let switched = cx.observe_global::<Language>(|this, cx| {
            let choice = cx.global::<Language>().choice;
            this.language.update(cx, |select, cx| {
                select.set_label(m::settings_region_language(), cx);
                select.set_options(language_options(), cx);
                select.set_selected_value(language_value(choice), cx);
            });
        });
        let activated = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        Self {
            draft,
            language,
            _subscriptions: vec![changed, switched, activated],
        }
    }

    fn formats(
        &self,
        localization: Localization,
        zone: &TimeZone,
        theme: Theme,
    ) -> Vec<SettingsRow> {
        let dates = DATE_FORMATS
            .into_iter()
            .map(|f| SegmentOption::new(date_value(f), sample_label(f, zone)))
            .collect();
        let date_draft = self.draft.clone();
        let time_draft = self.draft.clone();
        vec![
            SettingsRow::new("region-date-row")
                .title(m::settings_region_date_format())
                .control(
                    Segmented::new("region-date", dates)
                        .value(Some(date_value(localization.date_format)))
                        .label(m::settings_region_date_format())
                        .theme(theme)
                        .on_change(move |value, _, cx| {
                            if let Some(format) = date_of(&value) {
                                set(&date_draft, Edit::DateFmt(format), cx);
                            }
                        }),
                )
                .theme(theme),
            SettingsRow::new("region-time-row")
                .title(m::settings_region_time_format())
                .control(
                    Segmented::new(
                        "region-time",
                        vec![
                            SegmentOption::new("24", m::settings_region_time_24h()),
                            SegmentOption::new("12", m::settings_region_time_12h()),
                        ],
                    )
                    .value(Some(time_value(localization.time_format)))
                    .label(m::settings_region_time_format())
                    .theme(theme)
                    .on_change(move |value, _, cx| {
                        if let Some(format) = time_of(&value) {
                            set(&time_draft, Edit::TimeFmt(format), cx);
                        }
                    }),
                )
                .theme(theme),
        ]
    }
}

impl Render for Region {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let zone = TimeZone::system();
        let language = SettingsCard::new("region-language-card")
            .title(m::settings_region_language_title())
            .theme(theme)
            .child(
                SettingsRow::new("region-language-row")
                    .title(m::settings_region_language())
                    .description(m::settings_region_language_desc())
                    .control(div().w(px(SELECT_WIDTH)).child(self.language.clone()))
                    .theme(theme),
            );
        let time = SettingsCard::new("region-time-card")
            .title(m::settings_region_time_title())
            .theme(theme)
            .child(
                SettingsRow::new("region-zone-row")
                    .title(m::settings_region_time_zone())
                    .description(m::settings_region_time_zone_desc())
                    .control(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(13.0 * FONT_MONO.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new(
                                "region-zone".into(),
                                SharedString::from(zone_name(&zone)),
                            )),
                    )
                    .theme(theme),
            );
        let time = match self.draft.server() {
            Server::Pending => time.child(
                LoadState::loading("region-loading", m::common_loading())
                    .rows(2)
                    .theme(theme),
            ),
            Server::Failed => {
                let retry = self.draft.clone();
                time.child(
                    LoadState::error("region-failed", m::settings_load_failed())
                        .on_retry(move |_, _, cx| reload(&retry, cx))
                        .theme(theme),
                )
            }
            Server::Loaded(values) => {
                time.children(self.formats(values.localization, &zone, theme))
            }
        };
        page(
            m::settings_region_desc(),
            vec![language.into_any_element(), time.into_any_element()],
            theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_round_trips() {
        for format in DATE_FORMATS {
            assert_eq!(date_of(date_value(format)), Some(format));
        }
        for format in [TimeFormat::H24, TimeFormat::H12] {
            assert_eq!(time_of(time_value(format)), Some(format));
        }
        assert_eq!(date_of("ymd"), None);
        assert_eq!(time_of("13"), None);
    }

    #[test]
    fn sample_dates_spell_each_pattern() {
        let zone = TimeZone::get("Europe/Berlin").unwrap();
        assert_eq!(sample_label(DateFormat::Dmy, &zone), "31 Dec 2026");
        assert_eq!(sample_label(DateFormat::Mdy, &zone), "Dec 31, 2026");
        assert_eq!(sample_label(DateFormat::Iso, &zone), "2026-12-31");
    }
}
