use std::cell::RefCell;
use std::collections::HashMap;

use icu_calendar::Gregorian;
use icu_datetime::input::{Date, DateTime, Time};
use icu_datetime::pattern::{DateTimePattern, FixedCalendarDateTimeNames};
use icu_locale_core::Locale as IcuLocale;
use jiff::Timestamp;
use jiff::civil;
use jiff::tz::TimeZone;
use writeable::TryWriteable;

use crate::locale::{Locale, locale};
use crate::messages as m;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DateFormat {
    #[default]
    Dmy,
    Mdy,
    Iso,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeFormat {
    #[default]
    H24,
    H12,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateStyle {
    pub locale: Locale,
    pub date_format: DateFormat,
    pub time_format: TimeFormat,
    pub time_zone: TimeZone,
}

impl DateStyle {
    pub fn current(date_format: DateFormat, time_format: TimeFormat) -> Self {
        Self {
            locale: locale(),
            date_format,
            time_format,
            time_zone: TimeZone::system(),
        }
    }

    fn intl(&self, english: &'static str) -> &'static str {
        match self.locale {
            Locale::En => english,
            other => other.language_tag(),
        }
    }

    fn civil(&self, epoch_ms: i64) -> Option<civil::DateTime> {
        let at = Timestamp::from_millisecond(epoch_ms).ok()?;
        Some(self.time_zone.to_datetime(at))
    }
}

const SIX_DAYS_MS: i64 = 6 * 24 * 60 * 60 * 1000;

type Names = (DateTimePattern, FixedCalendarDateTimeNames<Gregorian>);

thread_local! {
    static NAMES: RefCell<HashMap<(&'static str, &'static str), Option<Names>>> =
        RefCell::new(HashMap::new());
}

fn load(tag: &str, pattern: &str) -> Option<Names> {
    let locale: IcuLocale = tag.parse().ok()?;
    let pattern: DateTimePattern = pattern.parse().ok()?;
    let mut names = FixedCalendarDateTimeNames::<Gregorian>::try_new(locale.into()).ok()?;
    names.include_for_pattern(&pattern).ok()?;
    Some((pattern, names))
}

fn format(tag: &'static str, pattern: &'static str, at: civil::DateTime) -> String {
    let Ok(date) = Date::try_new_gregorian(i32::from(at.year()), at.month() as u8, at.day() as u8)
    else {
        return String::new();
    };
    let Ok(time) = Time::try_new(at.hour() as u8, at.minute() as u8, at.second() as u8, 0) else {
        return String::new();
    };
    let input = DateTime { date, time };
    NAMES.with(|cache| {
        let mut cache = cache.borrow_mut();
        let Some((pattern, names)) = cache
            .entry((tag, pattern))
            .or_insert_with(|| load(tag, pattern))
        else {
            return String::new();
        };
        match names
            .with_pattern_unchecked(pattern)
            .format(&input)
            .try_write_to_string()
        {
            Ok(s) => s.into_owned(),
            Err((_, s)) => s.into_owned(),
        }
    })
}

fn day_month(tag: &str) -> &'static str {
    match tag {
        "de" => "dd. MMM",
        "pt-PT" => "dd/MM",
        _ => "dd MMM",
    }
}

fn day_month_year(tag: &str) -> &'static str {
    match tag {
        "de" => "d. MMM y",
        "pt-PT" => "d/MM/y",
        _ => "d MMM y",
    }
}

fn month_field(tag: &str) -> &'static str {
    match tag {
        "pt-PT" => "MM",
        _ => "MMM",
    }
}

fn month_first(at: civil::DateTime, with_year: bool, style: &DateStyle) -> String {
    let tag = style.locale.language_tag();
    let month = format(tag, month_field(tag), at);
    if with_year {
        format!("{month} {}, {}", format(tag, "d", at), format(tag, "y", at))
    } else {
        format!("{month} {}", format(tag, "dd", at))
    }
}

pub fn format_clock(epoch_ms: i64, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    match style.time_format {
        TimeFormat::H12 => format(style.intl("en-US"), "h:mm a", at),
        TimeFormat::H24 => format(style.intl("en-GB"), "HH:mm", at),
    }
}

pub fn format_weekday(epoch_ms: i64, long: bool, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    format(style.intl("en-GB"), if long { "cccc" } else { "ccc" }, at)
}

pub fn format_date_short(epoch_ms: i64, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    match style.date_format {
        DateFormat::Mdy if style.locale != Locale::En => month_first(at, false, style),
        DateFormat::Mdy => format("en-US", "MMM dd", at),
        DateFormat::Iso => format("en-CA", "MM-dd", at),
        DateFormat::Dmy => {
            let tag = style.intl("en-GB");
            format(tag, day_month(tag), at)
        }
    }
}

pub fn format_date_long(epoch_ms: i64, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    match style.date_format {
        DateFormat::Mdy if style.locale != Locale::En => month_first(at, true, style),
        DateFormat::Mdy => format("en-US", "MMM d, y", at),
        DateFormat::Iso => format("en-CA", "y-MM-dd", at),
        DateFormat::Dmy => {
            let tag = style.intl("en-GB");
            format(tag, day_month_year(tag), at)
        }
    }
}

pub fn format_month_short(epoch_ms: i64, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    format(style.locale.language_tag(), "MMM", at)
}

pub fn format_date_spelled(epoch_ms: i64, style: &DateStyle) -> String {
    let Some(at) = style.civil(epoch_ms) else {
        return String::new();
    };
    let tag = style.locale.language_tag();
    let pattern = match style.locale {
        Locale::En => "MMMM d, y",
        Locale::De => "d. MMMM y",
        Locale::Fr => "d MMMM y",
        Locale::Pt => "d 'de' MMMM 'de' y",
    };
    format(tag, pattern, at)
}

pub fn format_day_utc(epoch_ms: i64) -> String {
    let Ok(at) = Timestamp::from_millisecond(epoch_ms) else {
        return String::new();
    };
    let at = TimeZone::UTC.to_datetime(at);
    let tag = match locale() {
        Locale::En => "en-GB",
        other => other.language_tag(),
    };
    format!("{:02} {} {}", at.day(), format(tag, "LLL", at), at.year())
}

fn same_day(epoch_ms: i64, now_ms: i64, style: &DateStyle) -> bool {
    match (style.civil(epoch_ms), style.civil(now_ms)) {
        (Some(at), Some(now)) => at.date() == now.date(),
        _ => false,
    }
}

fn this_week(epoch_ms: i64, now_ms: i64) -> bool {
    (0..SIX_DAYS_MS).contains(&now_ms.saturating_sub(epoch_ms))
}

pub fn format_row_time(epoch_ms: i64, now_ms: i64, style: &DateStyle) -> String {
    if same_day(epoch_ms, now_ms, style) {
        return format_clock(epoch_ms, style);
    }
    if this_week(epoch_ms, now_ms) {
        return format_weekday(epoch_ms, false, style);
    }
    format_date_short(epoch_ms, style)
}

pub fn format_when_long(epoch_ms: i64, now_ms: i64, style: &DateStyle) -> String {
    let clock = format_clock(epoch_ms, style);
    if same_day(epoch_ms, now_ms, style) {
        return m::mailbox_when_today_at(clock);
    }
    let day = if this_week(epoch_ms, now_ms) {
        format_weekday(epoch_ms, true, style)
    } else {
        format_date_short(epoch_ms, style)
    };
    m::mailbox_when_day_at(day, clock)
}

pub fn format_when_short(epoch_ms: i64, now_ms: i64, style: &DateStyle) -> String {
    if same_day(epoch_ms, now_ms, style) {
        return format_clock(epoch_ms, style);
    }
    format_when_long(epoch_ms, now_ms, style)
}

pub fn format_event_when(epoch_ms: i64, style: &DateStyle) -> String {
    m::mailbox_event_when(
        format_weekday(epoch_ms, false, style),
        format_date_long(epoch_ms, style),
        format_clock(epoch_ms, style),
    )
}
