use base64::Engine;
use serde::Deserialize;
use thelemail_files::{FileText, LIMITS, Limits, extract_file};

#[derive(Deserialize)]
struct Fixture {
    limits: Limits,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    filename: String,
    mime: String,
    limits: serde_json::Map<String, serde_json::Value>,
    bytes: String,
    expected: FileText,
}

fn fixture() -> Fixture {
    let raw = include_str!("../../../fixtures/search/files.json");
    serde_json::from_str(raw).expect("fixture")
}

fn limits_for(overrides: &serde_json::Map<String, serde_json::Value>) -> Limits {
    let mut base = serde_json::to_value(LIMITS).expect("limits");
    for (key, value) in overrides {
        base[key] = value.clone();
    }
    serde_json::from_value(base).expect("limits")
}

#[test]
fn limits_match_web() {
    assert_eq!(fixture().limits, LIMITS);
}

#[test]
fn files_extract_like_web() {
    let mut failures = Vec::new();
    for case in fixture().cases {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&case.bytes)
            .expect("bytes");
        let got = extract_file(&bytes, &case.filename, &case.mime, limits_for(&case.limits));
        if got != case.expected {
            failures.push(format!(
                "{}\n  want {:?}\n  got  {:?}",
                case.name, case.expected, got
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
