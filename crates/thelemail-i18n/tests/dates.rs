use std::sync::Mutex;

use serde_json::Value;
use thelemail_i18n::dates::{
    format_clock, format_date_long, format_date_short, format_event_when, format_row_time,
    format_weekday, format_when_long, format_when_short,
};
use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat, set_locale};

static LOCALE: Mutex<()> = Mutex::new(());

fn fixtures() -> Value {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/i18n/dates.json"
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn style(case: &Value, date_format: DateFormat, time_format: TimeFormat) -> DateStyle {
    DateStyle {
        locale: Locale::parse(case["locale"].as_str().unwrap()).unwrap(),
        date_format,
        time_format,
        time_zone: jiff::tz::TimeZone::get(case["zone"].as_str().unwrap()).unwrap(),
    }
}

fn date_format(code: &str) -> DateFormat {
    match code {
        "dmy" => DateFormat::Dmy,
        "mdy" => DateFormat::Mdy,
        _ => DateFormat::Iso,
    }
}

fn time_format(code: &str) -> TimeFormat {
    if code == "12" {
        TimeFormat::H12
    } else {
        TimeFormat::H24
    }
}

#[test]
fn mail_dates_match_web() {
    let _locale = LOCALE.lock().unwrap();
    let all = fixtures();
    for case in all["formats"].as_array().unwrap() {
        let epoch = case["epoch"].as_i64().unwrap();
        let expect = |key: &str| case[key].as_str().unwrap().to_owned();
        let label = format!("{case}");
        for tf in ["24", "12"] {
            let s = style(case, DateFormat::Dmy, time_format(tf));
            assert_eq!(
                format_clock(epoch, &s),
                expect(&format!("clock{tf}")),
                "{label}"
            );
        }
        for tf in ["24", "12"] {
            let s = style(case, DateFormat::Dmy, time_format(tf));
            set_locale(s.locale);
            assert_eq!(
                format_event_when(epoch, &s),
                expect(&format!("event{tf}")),
                "{label}"
            );
        }
        let s = style(case, DateFormat::Dmy, TimeFormat::H24);
        assert_eq!(
            format_weekday(epoch, false, &s),
            expect("weekday"),
            "{label}"
        );
        assert_eq!(
            format_weekday(epoch, true, &s),
            expect("weekdayLong"),
            "{label}"
        );
        for df in ["dmy", "mdy", "iso"] {
            let s = style(case, date_format(df), TimeFormat::H24);
            assert_eq!(
                format_date_short(epoch, &s),
                expect(&format!("short_{df}")),
                "{label}"
            );
            assert_eq!(
                format_date_long(epoch, &s),
                expect(&format!("long_{df}")),
                "{label}"
            );
        }
    }
}

#[test]
fn row_times_match_web() {
    let _locale = LOCALE.lock().unwrap();
    let all = fixtures();
    let pairs = all["pairs"].as_array().unwrap();
    for row in all["rows"].as_array().unwrap() {
        let s = style(
            row,
            date_format(row["dateFormat"].as_str().unwrap()),
            time_format(row["timeFormat"].as_str().unwrap()),
        );
        set_locale(s.locale);
        let column = |key: &str, i: usize| row[key][i].as_str().unwrap().to_owned();
        for (i, pair) in pairs.iter().enumerate() {
            let epoch = pair[0].as_i64().unwrap();
            let now = pair[1].as_i64().unwrap();
            let at = format!("{} {} {epoch} {now}", row["locale"], row["zone"]);
            assert_eq!(
                format_row_time(epoch, now, &s),
                column("outputs", i),
                "{at}"
            );
            assert_eq!(
                format_when_long(epoch, now, &s),
                column("whenLong", i),
                "{at}"
            );
            assert_eq!(
                format_when_short(epoch, now, &s),
                column("whenShort", i),
                "{at}"
            );
        }
    }
}
