use serde_json::Value;
use thelemail_i18n::dates::{
    format_clock, format_date_long, format_date_short, format_row_time, format_weekday,
};
use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat};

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
    let all = fixtures();
    let pairs = all["pairs"].as_array().unwrap();
    for row in all["rows"].as_array().unwrap() {
        let s = style(
            row,
            date_format(row["dateFormat"].as_str().unwrap()),
            time_format(row["timeFormat"].as_str().unwrap()),
        );
        for (pair, output) in pairs.iter().zip(row["outputs"].as_array().unwrap()) {
            let epoch = pair[0].as_i64().unwrap();
            let now = pair[1].as_i64().unwrap();
            assert_eq!(
                format_row_time(epoch, now, &s),
                output.as_str().unwrap(),
                "{row} {epoch} {now}"
            );
        }
    }
}
