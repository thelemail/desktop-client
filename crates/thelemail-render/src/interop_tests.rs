use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use std::collections::BTreeMap;

use crate::dom::canonical_body;
use crate::{InlinePart, InlineParts, SanitizeOptions, sanitize_html, sanitize_signature_html};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/render");

fn load<T: for<'de> Deserialize<'de>>(name: &str) -> T {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/{name}")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    mime_type: String,
    data: String,
}

#[derive(Deserialize)]
struct SanitizeCase {
    name: String,
    input: String,
    strip: String,
    keep: String,
}

#[derive(Deserialize)]
struct SanitizeFixture {
    inline: BTreeMap<String, Part>,
    cases: Vec<SanitizeCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignatureCase {
    name: String,
    input: String,
    keep_remote_images: bool,
    output: String,
}

fn without_native_drops(html: &str) -> String {
    let mut dom = crate::dom::parse(&format!("<remove></remove>{html}"));
    let body = dom.first_element(crate::dom::DOCUMENT, "body").unwrap();
    for node in dom.descendants(body) {
        let tag = dom
            .element_name(node)
            .map(|n| n.local.to_string())
            .unwrap_or_default();
        if let Some(attrs) = dom.attrs_mut(node) {
            attrs.retain(|attr| {
                attr.name != "poster"
                    && attr.name != "xlink:href"
                    && (attr.name != "src" || tag == "img")
                    && (attr.name != "href" || tag == "a" || tag == "area")
            });
        }
    }
    let first = dom.first_child(body).unwrap();
    dom.detach(first);
    dom.inner_html(body)
}

fn same_dom(rust: &str, web: &str) -> bool {
    canonical_body(rust) == canonical_body(&without_native_drops(web))
}

#[test]
fn sanitizer_matches_web() {
    let fixture: SanitizeFixture = load("sanitize.json");
    let inline: InlineParts = fixture
        .inline
        .into_iter()
        .map(|(cid, part)| {
            (
                cid,
                InlinePart {
                    mime_type: part.mime_type,
                    data: STANDARD.decode(part.data).unwrap(),
                },
            )
        })
        .collect();
    let mut failures = Vec::new();
    for case in &fixture.cases {
        for (strip, expected) in [(true, &case.strip), (false, &case.keep)] {
            let out = sanitize_html(
                &case.input,
                &SanitizeOptions {
                    inline: &inline,
                    strip_tracking: strip,
                },
            );
            if !same_dom(&out, expected) {
                failures.push(format!(
                    "{} strip={strip}\n  rust: {}\n  web:  {}",
                    case.name,
                    canonical_body(&out),
                    canonical_body(&without_native_drops(expected))
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn signature_sanitizer_matches_web() {
    let mut failures = Vec::new();
    for case in load::<Vec<SignatureCase>>("signature.json") {
        let out = sanitize_signature_html(&case.input, case.keep_remote_images);
        if !same_dom(&out, &case.output) {
            failures.push(format!(
                "{} keep={}\n  rust: {}\n  web:  {}",
                case.name,
                case.keep_remote_images,
                canonical_body(&out),
                canonical_body(&case.output)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Purify {
    html_tags: Vec<String>,
    svg_tags: Vec<String>,
    svg_filters: Vec<String>,
    svg_disallowed: Vec<String>,
    math_ml_tags: Vec<String>,
    math_ml_disallowed: Vec<String>,
    html_attrs: Vec<String>,
    svg_attrs: Vec<String>,
    math_ml_attrs: Vec<String>,
    xml_attrs: Vec<String>,
    forbid_contents: Vec<String>,
    data_uri_tags: Vec<String>,
    uri_safe_attrs: Vec<String>,
    clobber_names: Vec<String>,
}

fn set(lists: &[&Vec<String>], lowercase: bool) -> Vec<String> {
    let mut out: Vec<String> = lists
        .iter()
        .flat_map(|list| list.iter())
        .map(|s| {
            if lowercase {
                s.to_lowercase()
            } else {
                s.clone()
            }
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn allowlists_are_dompurify_defaults() {
    use crate::allowlist::*;
    let p: Purify = load("dompurify.json");
    assert_eq!(
        owned(&ALLOWED_TAGS),
        set(
            &[&p.html_tags, &p.svg_tags, &p.svg_filters, &p.math_ml_tags],
            true
        )
    );
    assert_eq!(
        owned(&ALLOWED_ATTRS),
        set(
            &[&p.html_attrs, &p.svg_attrs, &p.math_ml_attrs, &p.xml_attrs],
            true
        )
    );
    assert_eq!(
        owned(&SVG_TAGS),
        set(&[&p.svg_tags, &p.svg_filters, &p.svg_disallowed], true)
    );
    assert_eq!(
        owned(&MATHML_TAGS),
        set(&[&p.math_ml_tags, &p.math_ml_disallowed], true)
    );
    assert_eq!(owned(&FORBID_CONTENTS), set(&[&p.forbid_contents], true));
    assert_eq!(owned(&DATA_URI_TAGS), set(&[&p.data_uri_tags], true));
    assert_eq!(owned(&URI_SAFE_ATTRS), set(&[&p.uri_safe_attrs], true));
    assert_eq!(owned(&CLOBBER_NAMES), set(&[&p.clobber_names], false));
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderSplit {
    name: String,
    html: Option<String>,
    text: Option<String>,
    src_doc: String,
    content_html: Option<String>,
    content_text: Option<String>,
    quoted: Option<String>,
    forwarded: bool,
}

fn same_document(rust: &str, web: &str) -> bool {
    let split = |doc: &str| -> Option<(String, String)> {
        let open = doc.find("<body>")? + "<body>".len();
        let close = doc.rfind("</body></html>")?;
        Some((doc[..open].to_owned(), doc[open..close].to_owned()))
    };
    match (split(rust), split(web)) {
        (Some((rust_head, rust_body)), Some((web_head, web_body))) => {
            rust_head == web_head && same_dom(&rust_body, &web_body)
        }
        _ => false,
    }
}

#[test]
fn rendered_split_matches_web() {
    let base = crate::base_style();
    let lean = |doc: &str| doc.replace(&base, "");
    for case in load::<Vec<RenderSplit>>("render-split.json") {
        let rendered = crate::render_body(
            crate::BodySource::Parts {
                html: case.html.as_deref(),
                text: case.text.as_deref(),
            },
            crate::RenderOptions {
                strip_tracking: true,
                utc_offset_seconds: 0,
            },
        );
        assert!(
            same_document(&lean(&rendered.src_doc), &case.src_doc),
            "{}\n{}\n{}",
            case.name,
            lean(&rendered.src_doc),
            case.src_doc
        );
        match (rendered.quoted_src_doc.as_deref(), case.quoted.as_deref()) {
            (Some(rust), Some(web)) => assert!(
                same_document(&lean(rust), web),
                "{}\n{}\n{web}",
                case.name,
                lean(rust)
            ),
            (rust, web) => assert_eq!(rust.is_some(), web.is_some(), "{}", case.name),
        }
        assert_eq!(rendered.forwarded, case.forwarded, "{}", case.name);
        if case.html.is_some() {
            match (
                rendered.content_html.as_deref(),
                case.content_html.as_deref(),
            ) {
                (Some(rust), Some(web)) => assert!(same_dom(rust, web), "{}", case.name),
                (rust, web) => assert_eq!(rust.is_some(), web.is_some(), "{}", case.name),
            }
        }
        if case.text.is_some() {
            assert_eq!(rendered.content_text, case.content_text, "{}", case.name);
        }
    }
}
