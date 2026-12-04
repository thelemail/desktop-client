use serde::Deserialize;
use thelemail_editor::source::{
    SourceKind, detect_source_kind, html_to_markdown, markdown_to_html, plain_to_html,
    render_source,
};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/signature/source.json"
);

#[derive(Deserialize)]
struct Cases {
    markdown: Vec<Markdown>,
    html: Vec<Html>,
    plain: Vec<Plain>,
    detect: Vec<Detect>,
}

#[derive(Deserialize)]
struct Markdown {
    input: String,
    html: String,
    rendered: String,
}

#[derive(Deserialize)]
struct Html {
    input: String,
    rendered: String,
}

#[derive(Deserialize)]
struct Plain {
    input: String,
    html: String,
    rendered: String,
}

#[derive(Deserialize)]
struct Detect {
    input: String,
    kind: String,
}

fn cases() -> Cases {
    serde_json::from_str(&std::fs::read_to_string(FIXTURES).unwrap()).unwrap()
}

fn check(failures: &mut Vec<String>, what: &str, input: &str, want: &str, got: &str) {
    if want != got {
        failures.push(format!("{what} {input:?}\n  want {want:?}\n  got  {got:?}"));
    }
}

#[test]
fn markdown_matches_marked() {
    let mut failures = Vec::new();
    for case in cases().markdown {
        check(
            &mut failures,
            "html",
            &case.input,
            &case.html,
            &markdown_to_html(&case.input),
        );
        check(
            &mut failures,
            "rendered",
            &case.input,
            &case.rendered,
            &render_source(SourceKind::Markdown, &case.input),
        );
    }
    assert!(
        failures.is_empty(),
        "{}\n{} failures",
        failures.join("\n"),
        failures.len()
    );
}

#[test]
fn html_matches_web() {
    let mut failures = Vec::new();
    for case in cases().html {
        check(
            &mut failures,
            "rendered",
            &case.input,
            &case.rendered,
            &render_source(SourceKind::Html, &case.input),
        );
    }
    assert!(
        failures.is_empty(),
        "{}\n{} failures",
        failures.join("\n"),
        failures.len()
    );
}

#[test]
fn plain_matches_web() {
    let mut failures = Vec::new();
    for case in cases().plain {
        check(
            &mut failures,
            "html",
            &case.input,
            &case.html,
            &plain_to_html(&case.input),
        );
        check(
            &mut failures,
            "rendered",
            &case.input,
            &case.rendered,
            &render_source(SourceKind::Plain, &case.input),
        );
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn detection_matches_web() {
    let mut failures = Vec::new();
    for case in cases().detect {
        let got = match detect_source_kind(&case.input) {
            SourceKind::Html => "html",
            SourceKind::Markdown => "markdown",
            SourceKind::Plain => "plain",
        };
        check(&mut failures, "kind", &case.input, &case.kind, got);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn html_to_markdown_round_trips_a_signature() {
    let html = "<p><strong>Ada Calloway</strong><br><em>Founder</em><br><a href=\"https://calloway.thelemail.test\">calloway.thelemail.test</a></p>";
    let markdown = html_to_markdown(html);
    assert_eq!(
        render_source(SourceKind::Markdown, &markdown).trim_end(),
        render_source(SourceKind::Html, html)
    );
    assert_eq!(
        html_to_markdown("<p>Ada <img data-thelemail-sig-image=\"k\" src=\"\" alt=\"\"></p>"),
        "Ada"
    );
}
