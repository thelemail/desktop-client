use serde::Deserialize;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/render");

fn load<T: for<'de> Deserialize<'de>>(name: &str) -> T {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[derive(Deserialize)]
struct Pair<I, O> {
    input: I,
    output: O,
}

#[test]
fn tracking_strip_matches_web() {
    for case in load::<Vec<Pair<String, String>>>("tracking.json") {
        assert_eq!(
            thelemail_render::strip_tracking_params(&case.input),
            case.output,
            "{}",
            case.input
        );
    }
}

#[test]
fn designed_detection_matches_web() {
    for case in load::<Vec<Pair<String, bool>>>("designed.json") {
        assert_eq!(
            thelemail_render::looks_designed(&case.input),
            case.output,
            "{}",
            case.input
        );
    }
}

#[test]
fn plain_to_html_matches_web() {
    for case in load::<Vec<Pair<String, String>>>("plain.json") {
        assert_eq!(
            thelemail_render::plain_to_html(&case.input),
            case.output,
            "{:?}",
            case.input
        );
    }
}

#[test]
fn css_scrub_matches_web() {
    for case in load::<Vec<Pair<String, String>>>("css.json") {
        assert_eq!(
            thelemail_render::scrub_css(&case.input),
            case.output,
            "{:?}",
            case.input
        );
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SrcDoc {
    body: String,
    wrap_plain: bool,
    output: String,
}

#[test]
fn reader_document_matches_web() {
    for case in load::<Vec<SrcDoc>>("srcdoc.json") {
        assert_eq!(
            thelemail_render::build_src_doc(&case.body, case.wrap_plain),
            case.output,
            "{:?}",
            case.body
        );
    }
}

#[derive(Deserialize)]
struct SplitCase {
    name: String,
    input: String,
    kind: String,
    #[serde(rename = "mainHtml")]
    main: String,
    #[serde(rename = "quotedHtml")]
    quoted: Option<String>,
}

#[derive(Deserialize)]
struct Splits {
    html: Vec<SplitCase>,
    text: Vec<SplitCase>,
}

fn kind_name(kind: thelemail_render::SplitKind) -> &'static str {
    match kind {
        thelemail_render::SplitKind::Quoted => "quoted",
        thelemail_render::SplitKind::Forwarded => "forwarded",
        thelemail_render::SplitKind::None => "none",
    }
}

fn check_split(case: &SplitCase, got: thelemail_render::QuoteSplit) {
    assert_eq!(kind_name(got.kind), case.kind, "{}", case.name);
    assert_eq!(got.main, case.main, "{}", case.name);
    assert_eq!(got.quoted, case.quoted, "{}", case.name);
}

#[test]
fn html_quote_split_matches_web() {
    for case in load::<Splits>("quote-split.json").html {
        check_split(&case, thelemail_render::split_quoted_html(&case.input));
    }
}

#[test]
fn text_quote_split_matches_web() {
    for case in load::<Splits>("quote-split.json").text {
        check_split(&case, thelemail_render::split_quoted_text(&case.input));
    }
}
