use serde_json::{Value, json};
use thelemail_search::query::{QuerySnapshot, meaning_split, parse_query};

fn fixtures() -> Value {
    serde_json::from_str(include_str!("../../../fixtures/search/parse.json")).unwrap()
}

fn snapshot(value: &Value) -> QuerySnapshot {
    QuerySnapshot {
        now: value["now"].as_i64().unwrap(),
        time_zone: value["timeZone"].as_str().unwrap().to_owned(),
    }
}

#[test]
fn every_web_parse_case_matches() {
    let fixtures = fixtures();
    let cases = fixtures["cases"].as_array().unwrap();
    assert!(cases.len() >= 190);
    let mut failures = Vec::new();
    for case in cases {
        let input = case["input"].as_str().unwrap();
        let got = match parse_query(input, &snapshot(&case["snapshot"])) {
            Ok(query) => json!({ "ok": true, "query": query.to_json() }),
            Err(error) => json!({ "ok": false, "error": error.to_json() }),
        };
        if got != case["result"] {
            failures.push(format!(
                "{input:?}\n  want {}\n  got  {got}",
                case["result"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

#[test]
fn meaning_split_matches_web() {
    let fixtures = fixtures();
    for case in fixtures["splits"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let query = parse_query(input, &snapshot(&case["snapshot"])).unwrap();
        let got = meaning_split(query.root.as_ref())
            .map(|s| json!({ "text": s.text, "rest": s.rest.as_ref().map(|r| r.to_json()) }))
            .unwrap_or(Value::Null);
        assert_eq!(got, case["split"], "{input}");
    }
}
