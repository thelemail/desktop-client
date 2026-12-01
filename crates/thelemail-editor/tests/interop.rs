use serde::Deserialize;
use thelemail_editor::Editor;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/editor");

fn load<T: for<'de> Deserialize<'de>>(name: &str) -> T {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[derive(Deserialize)]
struct Parsed {
    name: String,
    input: String,
    html: String,
    text: String,
}

#[test]
fn parse_matches_web() {
    let cases: Vec<Parsed> = load("parse.json");
    let mut failures = Vec::new();
    for case in &cases {
        let editor = Editor::from_html(&case.input);
        if editor.html() != case.html || editor.text() != case.text {
            failures.push(format!(
                "{}\n  want {:?} {:?}\n  got  {:?} {:?}",
                case.name,
                case.html,
                case.text,
                editor.html(),
                editor.text()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[derive(Deserialize)]
struct Autolinked {
    word: String,
    html: String,
}

#[test]
fn autolink_matches_web() {
    let cases: Vec<Autolinked> = load("autolink.json");
    let mut failures = Vec::new();
    for case in &cases {
        let mut editor = Editor::from_html("<p></p>");
        for c in case.word.chars().chain([' ']) {
            editor.insert_text(&c.to_string());
        }
        if editor.html() != case.html {
            failures.push(format!(
                "{:?}\n  want {}\n  got  {}",
                case.word,
                case.html,
                editor.html()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
