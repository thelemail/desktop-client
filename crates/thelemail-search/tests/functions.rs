use serde_json::{Value, json};
use thelemail_search::analysis::{
    ascii_domain, domain_of, filename_literals, has_unsegmented, literals,
};
use thelemail_search::excerpt::{ExcerptPart, Highlight, HighlightKind, Span, highlight};
use thelemail_search::functions::{
    bounded, compare_code_points, edit_distance, extension, near_within, significant,
};
use thelemail_search::suggest::allowed_edits;
use thelemail_search::text::normalize;

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect()
}

fn chars(v: &Value) -> Vec<char> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().chars().next().unwrap())
        .collect()
}

fn spans(list: &[Span]) -> Value {
    json!(
        list.iter()
            .map(|s| json!({ "start": s.start, "end": s.end }))
            .collect::<Vec<_>>()
    )
}

fn part(v: &Value) -> ExcerptPart {
    ExcerptPart {
        field: v["field"].as_i64().unwrap(),
        text: s(&v["text"]).to_owned(),
        attachment_id: v["attachmentId"].as_str().map(str::to_owned),
        locator: v["locator"].as_i64(),
        place: v["place"].as_str().map(str::to_owned),
    }
}

fn mark(v: &Value) -> Highlight {
    Highlight {
        kind: match s(&v["kind"]) {
            "words" => HighlightKind::Words,
            "prefix" => HighlightKind::Prefix,
            _ => HighlightKind::Literal,
        },
        text: s(&v["text"]).to_owned(),
        fields: v["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_i64().unwrap())
            .collect(),
    }
}

fn without_null_place(mut v: Value) -> Value {
    if let Some(excerpt) = v.get_mut("excerpt").and_then(Value::as_object_mut)
        && excerpt.get("place").is_none_or(Value::is_null)
    {
        excerpt.remove("place");
    }
    v
}

#[test]
fn helper_functions_match_web() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../../fixtures/search/functions.json")).unwrap();
    let calls = fixtures["calls"].as_array().unwrap();
    let mut failures = Vec::new();
    for call in calls {
        let a = call["args"].as_array().unwrap();
        let got = match s(&call["fn"]) {
            "literals" => json!(literals(s(&a[0]))),
            "filenameLiterals" => json!(filename_literals(s(&a[0]))),
            "hasUnsegmented" => json!(has_unsegmented(s(&a[0]))),
            "normalize" => json!(normalize(s(&a[0]))),
            "domainOf" => json!(domain_of(s(&a[0]))),
            "asciiDomain" => json!(ascii_domain(s(&a[0]))),
            "bounded" => json!(bounded(a[0].as_str(), a[1].as_str().unwrap_or(""))),
            "significant" => json!(significant(a[0].as_f64().unwrap())),
            "editDistance" => json!(edit_distance(
                &chars(&a[0]),
                &chars(&a[1]),
                a[2].as_u64().unwrap() as usize
            )),
            "allowedEdits" => json!(allowed_edits(a[0].as_u64().unwrap() as usize)),
            "compareCodePoints" => json!(compare_code_points(s(&a[0]), s(&a[1])) as i8),
            "extension" => json!(extension(s(&a[0]))),
            "nearWithin" => json!(near_within(
                &strings(&a[0]),
                &strings(&a[1]),
                &strings(&a[2]),
                a[3].as_u64().unwrap() as usize
            )),
            "highlight" => {
                let parts: Vec<ExcerptPart> = a[1].as_array().unwrap().iter().map(part).collect();
                let marks: Vec<Highlight> = a[2].as_array().unwrap().iter().map(mark).collect();
                let h = highlight(a[0].as_str(), &parts, &marks);
                without_null_place(json!({
                    "subject": spans(&h.subject),
                    "excerpt": h.excerpt.map(|e| json!({
                        "text": e.text,
                        "spans": spans(&e.spans),
                        "clippedStart": e.clipped_start,
                        "clippedEnd": e.clipped_end,
                        "field": e.field,
                        "attachmentId": e.attachment_id,
                        "locator": e.locator,
                        "place": e.place,
                    })),
                    "fields": h.fields,
                }))
            }
            other => panic!("unhandled fixture function {other}"),
        };
        let want = if call["fn"] == "highlight" {
            without_null_place(call["result"].clone())
        } else {
            call["result"].clone()
        };
        let equal = match (&got, &want) {
            (Value::Number(g), Value::Number(w)) => g.as_f64() == w.as_f64(),
            _ => got == want,
        };
        if !equal {
            failures.push(format!(
                "{} {}\n  want {want}\n  got  {got}",
                call["fn"], call["args"]
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} differ:\n{}",
        failures.len(),
        calls.len(),
        failures.join("\n")
    );
}
