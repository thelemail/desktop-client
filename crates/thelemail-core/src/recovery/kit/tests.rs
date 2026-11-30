use base64::Engine as _;
use serde_json::Value;

use super::*;

fn fixtures() -> Value {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/recovery/kit.json"
    ))
    .unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn text(raw: &Value) -> KitText {
    let s = |k: &str| raw[k].as_str().unwrap().to_owned();
    KitText {
        eyebrow: s("eyebrow"),
        title: s("title"),
        account_label: s("accountLabel"),
        created_label: s("createdLabel"),
        phrase_heading: s("phraseHeading"),
        sections: raw["sections"]
            .as_array()
            .unwrap()
            .iter()
            .map(|section| Section {
                heading: section["heading"].as_str().unwrap().to_owned(),
                body: section["body"].as_str().unwrap().to_owned(),
            })
            .collect(),
        footer: s("footer"),
    }
}

#[test]
fn kits_match_the_web_byte_for_byte() {
    for case in fixtures()["cases"].as_array().unwrap() {
        let input = &case["input"];
        let words: Vec<Zeroizing<String>> = input["words"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| Zeroizing::new(w.as_str().unwrap().to_owned()))
            .collect();
        let text = text(&input["text"]);
        let built = build(&KitInput {
            words: &words,
            email: input["email"].as_str().unwrap(),
            created: input["created"].as_str().unwrap(),
            text: &text,
        });
        let expected = base64::engine::general_purpose::STANDARD
            .decode(case["pdf"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&built),
            String::from_utf8_lossy(&expected),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn numbers_follow_javascript_to_fixed() {
    for (v, expected) in [
        (0.0, "0"),
        (-0.0, "0"),
        (595.28, "595.28"),
        (841.89, "841.89"),
        (0.125, "0.13"),
        (1.005, "1"),
        (2.675, "2.67"),
        (155.76, "155.76"),
        (10.5, "10.5"),
        (-7.254, "-7.25"),
        (-0.001, "0"),
        (74.0, "74"),
    ] {
        assert_eq!(num(v), expected, "{v}");
    }
}

#[test]
fn created_dates_match_the_web() {
    use thelemail_i18n::dates::format_date_spelled;
    use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat};
    for case in fixtures()["dates"].as_array().unwrap() {
        let style = DateStyle {
            locale: Locale::parse(case["locale"].as_str().unwrap()).unwrap(),
            date_format: DateFormat::Dmy,
            time_format: TimeFormat::H24,
            time_zone: jiff::tz::TimeZone::get(case["zone"].as_str().unwrap()).unwrap(),
        };
        assert_eq!(
            format_date_spelled(case["epoch"].as_i64().unwrap(), &style),
            case["created"].as_str().unwrap(),
            "{case}"
        );
    }
}
