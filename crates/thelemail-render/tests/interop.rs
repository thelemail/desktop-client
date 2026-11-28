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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    from_display: String,
    from_address: String,
    to_line: String,
    cc_line: Option<String>,
    epoch: i64,
    subject: String,
    html: Option<String>,
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Build {
    locale: String,
    zone: String,
    date_format: String,
    time_format: String,
    source: usize,
    reply_attribution: String,
    reply_quote_html: String,
    reply_quote_text: String,
    forward_quote_html: String,
    forward_quote_text: String,
}

#[derive(Deserialize)]
struct Builds {
    sources: Vec<Source>,
    builds: Vec<Build>,
    snippets: Vec<Pair<String, String>>,
}

#[test]
fn quote_builders_match_web() {
    use thelemail_i18n::{DateFormat, DateStyle, Locale, TimeFormat};
    let all = load::<Builds>("quote-build.json");
    let sources: Vec<thelemail_render::QuoteSource> = all
        .sources
        .into_iter()
        .map(|s| thelemail_render::QuoteSource {
            from_display: s.from_display,
            from_address: s.from_address,
            to_line: s.to_line,
            cc_line: s.cc_line,
            epoch_ms: s.epoch,
            subject: s.subject,
            html: s.html,
            text: s.text,
        })
        .collect();
    for b in all.builds {
        let style = DateStyle {
            locale: Locale::parse(&b.locale).unwrap(),
            date_format: match b.date_format.as_str() {
                "dmy" => DateFormat::Dmy,
                "mdy" => DateFormat::Mdy,
                _ => DateFormat::Iso,
            },
            time_format: if b.time_format == "12" {
                TimeFormat::H12
            } else {
                TimeFormat::H24
            },
            time_zone: jiff::tz::TimeZone::get(&b.zone).unwrap(),
        };
        let src = &sources[b.source];
        let label = format!(
            "{} {} {} {} #{}",
            b.locale, b.zone, b.date_format, b.time_format, b.source
        );
        assert_eq!(
            thelemail_render::reply_attribution(src, &style),
            b.reply_attribution,
            "{label}"
        );
        assert_eq!(
            thelemail_render::reply_quote_html(src, &style),
            b.reply_quote_html,
            "{label}"
        );
        assert_eq!(
            thelemail_render::reply_quote_text(src, &style),
            b.reply_quote_text,
            "{label}"
        );
        assert_eq!(
            thelemail_render::forward_quote_html(src, &style),
            b.forward_quote_html,
            "{label}"
        );
        assert_eq!(
            thelemail_render::forward_quote_text(src, &style),
            b.forward_quote_text,
            "{label}"
        );
    }
    for case in all.snippets {
        assert_eq!(
            thelemail_render::snippet_source(&case.input),
            case.output,
            "{:?}",
            case.input
        );
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Fold {
    Focus {
        spec: String,
        preferred: Option<String>,
        output: Option<String>,
    },
    Initial {
        spec: String,
        focus: Option<String>,
        output: Vec<String>,
    },
    Rows {
        spec: String,
        open: Vec<String>,
        revealed: bool,
        output: Vec<Vec<usize>>,
    },
}

fn fold_entries(spec: &str) -> Vec<thelemail_render::FoldEntry> {
    spec.chars()
        .enumerate()
        .map(|(i, c)| thelemail_render::FoldEntry {
            id: match c {
                '_' => None,
                '0' => Some(String::new()),
                _ => Some(format!("m{i}")),
            },
            unread: matches!(c, 'u' | 'U'),
            me: matches!(c, 'M' | 'U'),
        })
        .collect()
}

#[test]
fn thread_fold_matches_web() {
    for case in load::<Vec<Fold>>("thread-fold.json") {
        match case {
            Fold::Focus {
                spec,
                preferred,
                output,
            } => {
                let entries = fold_entries(&spec);
                assert_eq!(
                    thelemail_render::focus_id_of(&entries, preferred.as_deref()),
                    output.as_deref(),
                    "{spec} {preferred:?}"
                );
            }
            Fold::Initial {
                spec,
                focus,
                output,
            } => {
                let entries = fold_entries(&spec);
                assert_eq!(
                    thelemail_render::initial_open_ids(&entries, focus.as_deref()),
                    output,
                    "{spec} {focus:?}"
                );
            }
            Fold::Rows {
                spec,
                open,
                revealed,
                output,
            } => {
                let entries = fold_entries(&spec);
                let open: std::collections::HashSet<String> = open.into_iter().collect();
                let rows: Vec<Vec<usize>> = thelemail_render::fold_rows(&entries, &open, revealed)
                    .into_iter()
                    .map(|row| match row {
                        thelemail_render::FoldRow::Entry(i) => vec![i],
                        thelemail_render::FoldRow::Fold { start, count } => {
                            vec![start, count]
                        }
                    })
                    .collect();
                assert_eq!(rows, output, "{spec} {open:?} {revealed}");
            }
        }
    }
}
