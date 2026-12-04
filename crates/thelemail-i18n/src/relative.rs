use crate::dates::{DateStyle, format_clock, format_date_long};
use crate::locale::{Locale, locale};
use crate::m;
use crate::plural::{Category, cardinal};

const MINUTE_MS: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Minute,
    Hour,
    Day,
}

fn group(locale: Locale, n: u64) -> String {
    let digits = n.to_string();
    let separator = match locale {
        Locale::En => ",",
        Locale::De => ".",
        Locale::Fr => "\u{202f}",
        Locale::Pt => "\u{a0}",
    };
    let min = if locale == Locale::Pt { 5 } else { 4 };
    if digits.len() < min {
        return digits;
    }
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push_str(separator);
        }
        out.push(c);
    }
    out
}

fn named(locale: Locale, unit: Unit, value: i64) -> Option<&'static str> {
    Some(match (locale, unit, value) {
        (Locale::En, Unit::Minute, 0) => "this minute",
        (Locale::En, Unit::Hour, 0) => "this hour",
        (Locale::En, Unit::Day, 0) => "today",
        (Locale::En, Unit::Day, 1) => "tomorrow",
        (Locale::En, Unit::Day, -1) => "yesterday",
        (Locale::De, Unit::Minute, 0) => "in dieser Minute",
        (Locale::De, Unit::Hour, 0) => "in dieser Stunde",
        (Locale::De, Unit::Day, 0) => "heute",
        (Locale::De, Unit::Day, 1) => "morgen",
        (Locale::De, Unit::Day, 2) => "übermorgen",
        (Locale::De, Unit::Day, -1) => "gestern",
        (Locale::De, Unit::Day, -2) => "vorgestern",
        (Locale::Fr, Unit::Minute, 0) => "cette minute-ci",
        (Locale::Fr, Unit::Hour, 0) => "cette heure-ci",
        (Locale::Fr, Unit::Day, 0) => "aujourd\u{2019}hui",
        (Locale::Fr, Unit::Day, 1) => "demain",
        (Locale::Fr, Unit::Day, 2) => "après-demain",
        (Locale::Fr, Unit::Day, -1) => "hier",
        (Locale::Fr, Unit::Day, -2) => "avant-hier",
        (Locale::Pt, Unit::Minute, 0) => "este minuto",
        (Locale::Pt, Unit::Hour, 0) => "esta hora",
        (Locale::Pt, Unit::Day, 0) => "hoje",
        (Locale::Pt, Unit::Day, 1) => "amanhã",
        (Locale::Pt, Unit::Day, 2) => "depois de amanhã",
        (Locale::Pt, Unit::Day, -1) => "ontem",
        (Locale::Pt, Unit::Day, -2) => "anteontem",
        _ => return None,
    })
}

fn noun(locale: Locale, unit: Unit, one: bool) -> &'static str {
    match (locale, unit, one) {
        (Locale::En, Unit::Minute, true) => "minute",
        (Locale::En, Unit::Minute, false) => "minutes",
        (Locale::En, Unit::Hour, true) => "hour",
        (Locale::En, Unit::Hour, false) => "hours",
        (Locale::En, Unit::Day, true) => "day",
        (Locale::En, Unit::Day, false) => "days",
        (Locale::De, Unit::Minute, true) => "Minute",
        (Locale::De, Unit::Minute, false) => "Minuten",
        (Locale::De, Unit::Hour, true) => "Stunde",
        (Locale::De, Unit::Hour, false) => "Stunden",
        (Locale::De, Unit::Day, true) => "Tag",
        (Locale::De, Unit::Day, false) => "Tagen",
        (Locale::Fr, Unit::Minute, true) => "minute",
        (Locale::Fr, Unit::Minute, false) => "minutes",
        (Locale::Fr, Unit::Hour, true) => "heure",
        (Locale::Fr, Unit::Hour, false) => "heures",
        (Locale::Fr, Unit::Day, true) => "jour",
        (Locale::Fr, Unit::Day, false) => "jours",
        (Locale::Pt, Unit::Minute, true) => "minuto",
        (Locale::Pt, Unit::Minute, false) => "minutos",
        (Locale::Pt, Unit::Hour, true) => "hora",
        (Locale::Pt, Unit::Hour, false) => "horas",
        (Locale::Pt, Unit::Day, true) => "dia",
        (Locale::Pt, Unit::Day, false) => "dias",
    }
}

pub fn format_relative_in(locale: Locale, value: i64, unit: Unit) -> String {
    if let Some(word) = named(locale, unit, value) {
        return word.to_owned();
    }
    let n = value.unsigned_abs();
    let one = cardinal(locale, n) == Category::One;
    let count = format!("{} {}", group(locale, n), noun(locale, unit, one));
    match (locale, value < 0) {
        (Locale::En, false) => format!("in {count}"),
        (Locale::En, true) => format!("{count} ago"),
        (Locale::De, false) => format!("in {count}"),
        (Locale::De, true) => format!("vor {count}"),
        (Locale::Fr, false) => format!("dans {count}"),
        (Locale::Fr, true) => format!("il y a {count}"),
        (Locale::Pt, false) => format!("dentro de {count}"),
        (Locale::Pt, true) => format!("há {count}"),
    }
}

fn rounded(diff_ms: i64) -> (i64, Unit) {
    let sign = diff_ms.signum();
    let minutes = (diff_ms.unsigned_abs() as f64 / MINUTE_MS as f64).round() as i64;
    if minutes < 60 {
        return (sign * minutes, Unit::Minute);
    }
    let hours = (minutes as f64 / 60.0).round() as i64;
    if hours < 24 {
        return (sign * hours, Unit::Hour);
    }
    (sign * (hours as f64 / 24.0).round() as i64, Unit::Day)
}

fn relative(diff_ms: i64) -> String {
    let (value, unit) = rounded(diff_ms);
    format_relative_in(locale(), value, unit)
}

pub fn time_since(at_ms: i64, now_ms: i64) -> String {
    let diff = at_ms.saturating_sub(now_ms);
    if diff > -MINUTE_MS {
        return m::common_just_now().to_owned();
    }
    relative(diff)
}

pub fn time_until(at_ms: i64, now_ms: i64) -> String {
    let diff = at_ms.saturating_sub(now_ms);
    if diff < MINUTE_MS {
        return m::common_in_a_moment().to_owned();
    }
    relative(diff)
}

pub fn format_moment(at_ms: i64, style: &DateStyle) -> String {
    format!(
        "{}, {}",
        format_date_long(at_ms, style),
        format_clock(at_ms, style)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_intl_relative_time_from_the_web() {
        let raw = include_str!("../../../fixtures/i18n/relative.json");
        let fixture: serde_json::Value = serde_json::from_str(raw).unwrap();
        let mut checked = 0;
        for locale in Locale::ALL {
            for (name, unit) in [
                ("minute", Unit::Minute),
                ("hour", Unit::Hour),
                ("day", Unit::Day),
            ] {
                let cases: Vec<(i64, String)> =
                    serde_json::from_value(fixture["cases"][locale.code()][name].clone()).unwrap();
                for (value, want) in cases {
                    assert_eq!(
                        format_relative_in(locale, value, unit),
                        want,
                        "{locale:?} {name} {value}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked > 1500);
    }

    #[test]
    fn rounding_follows_the_web_thresholds() {
        assert_eq!(rounded(-90_000), (-2, Unit::Minute));
        assert_eq!(rounded(59 * MINUTE_MS), (59, Unit::Minute));
        assert_eq!(rounded(59 * MINUTE_MS + 40_000), (1, Unit::Hour));
        assert_eq!(rounded(-23 * 60 * MINUTE_MS), (-23, Unit::Hour));
        assert_eq!(rounded(36 * 60 * MINUTE_MS), (2, Unit::Day));
    }

    #[test]
    fn the_last_minute_reads_as_just_now_and_the_next_as_a_moment() {
        assert_eq!(time_since(1_000, 30_000), m::common_just_now());
        assert_eq!(time_until(30_000, 1_000), m::common_in_a_moment());
    }
}
