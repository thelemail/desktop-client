use base64::Engine as _;
use serde::Deserialize;
use thelemail_search::extract::html::html_to_text;
use thelemail_search::extract::{Extracted, LIMITS, Limits, extract_mime};
use thelemail_search::regions::regions;

#[derive(Deserialize)]
struct Message {
    name: String,
    mime: String,
    limits: Limits,
    expected: Extracted,
}

#[derive(Deserialize)]
struct Pair<T> {
    input: String,
    expected: T,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Region {
    field: i64,
    text: String,
}

#[derive(Deserialize)]
struct Fixtures {
    limits: Limits,
    messages: Vec<Message>,
    html: Vec<Pair<String>>,
    regions: Vec<Pair<Vec<Region>>>,
}

fn fixtures() -> Fixtures {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/search/extract.json"
    ))
    .expect("extract fixtures");
    serde_json::from_str(&raw).expect("parse fixtures")
}

#[test]
fn the_limits_match_web() {
    assert_eq!(fixtures().limits, LIMITS);
}

#[test]
fn messages_extract_like_web() {
    let mut failed = Vec::new();
    let cases = fixtures().messages;
    assert!(cases.len() >= 25);
    assert!(cases.iter().any(|c| c.expected.parts.len() > 3));
    for case in cases {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&case.mime)
            .expect("mime");
        let got = extract_mime(&bytes, case.limits);
        if got != case.expected {
            failed.push(format!(
                "{}\n  want {:?}\n  got  {:?}",
                case.name, case.expected, got
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn html_becomes_text_like_web() {
    let mut failed = Vec::new();
    for case in fixtures().html {
        let got = html_to_text(&case.input);
        if got != case.expected {
            failed.push(format!(
                "{:?}: want {:?} got {:?}",
                case.input, case.expected, got
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn regions_split_like_web() {
    for case in fixtures().regions {
        let got: Vec<Region> = regions(&case.input)
            .into_iter()
            .map(|r| Region {
                field: r.field,
                text: r.text,
            })
            .collect();
        assert_eq!(got, case.expected, "{:?}", case.input);
    }
}
