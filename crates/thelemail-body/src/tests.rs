use serde::Deserialize;
use thelemail_render::{BodySource, RenderOptions, Theme, build_src_doc, render_body};

use crate::document::{match_ranges, to_straight_bgra, word_bounds};
use crate::{BodyDocument, OutlineRole};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/render");

#[derive(Deserialize)]
struct Hostile {
    name: String,
    html: String,
}

fn hostile() -> Vec<Hostile> {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/hostile.json")).unwrap();
    serde_json::from_str(&raw).unwrap()
}

fn plain(html: &str) -> BodyDocument {
    BodyDocument::new(&build_src_doc(html, false), Theme::Light, 600.0, 1.0)
}

#[test]
fn raw_hostile_html_never_reaches_beyond_memory() {
    for case in hostile() {
        let doc = BodyDocument::new(&case.html, Theme::Dark, 600.0, 1.0);
        for request in doc.net().requests() {
            assert!(
                !request.served || request.url.starts_with("data:"),
                "{}: {request:?}",
                case.name
            );
        }
    }
}

#[test]
fn remote_references_are_refused_and_counted() {
    let html = r#"<!doctype html><html><head><link rel="stylesheet" href="http://127.0.0.1:9/a.css"><style>@import url(http://127.0.0.1:9/b.css); body{background:url(http://127.0.0.1:9/c.png)}</style></head><body><img src="http://127.0.0.1:9/d.png"><img src="file:///etc/hosts"><img src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7"></body></html>"#;
    let doc = BodyDocument::new(html, Theme::Light, 600.0, 1.0);
    assert_eq!(doc.net().served(), 1);
    assert!(doc.net().refused() >= 3, "{}", doc.net().refused());
}

#[test]
fn sanitized_hostile_bodies_make_no_requests_at_all() {
    for case in hostile() {
        let rendered = render_body(
            BodySource::Parts {
                html: Some(&case.html),
                text: None,
            },
            RenderOptions::default(),
        );
        let doc = BodyDocument::new(&rendered.src_doc, Theme::Light, 600.0, 1.0);
        for request in doc.net().requests() {
            assert!(
                request.url.starts_with("data:") || request.url == "about:blank",
                "{}: {request:?}",
                case.name
            );
        }
    }
}

#[test]
fn height_follows_content_and_survives_a_theme_change() {
    let short = plain("<p>One line</p>");
    let mut long = plain(&"<p>Line</p>".repeat(40));
    assert!(
        short.height() > 10.0 && short.height() < 80.0,
        "{}",
        short.height()
    );
    let before = long.height();
    assert!(before > short.height() * 10.0);
    long.set_theme(Theme::Dark);
    assert_eq!(long.theme(), Theme::Dark);
    assert!((long.height() - before).abs() < 1.0);
}

#[test]
fn narrower_width_wraps_taller() {
    let mut doc = plain(&"word ".repeat(200));
    let wide = doc.height();
    doc.set_width(200.0);
    assert!(doc.height() > wide * 2.0);
}

#[test]
fn designed_bodies_fit_the_width_by_zooming_out() {
    let html = r##"<table width="1200" bgcolor="#eeeeee"><tr><td>wide</td></tr></table>"##;
    let doc = BodyDocument::new(&build_src_doc(html, false), Theme::Light, 600.0, 1.0);
    assert!(doc.designed());
    assert!((doc.zoom() - 0.5).abs() < 0.05, "{}", doc.zoom());
    let plain = plain(r#"<table width="1200"><tr><td>wide</td></tr></table>"#);
    assert_eq!(plain.zoom(), 1.0);
}

#[test]
fn links_are_found_under_the_pointer() {
    let doc =
        plain(r#"<p><a href="https://calloway.test/x"><b>Open the report</b></a></p><p>after</p>"#);
    let outline = doc.outline();
    let link = outline
        .iter()
        .flat_map(|node| &node.children)
        .find(|child| matches!(child.role, OutlineRole::Link(_)))
        .expect("link in outline");
    let (x, y) = (link.rect.x + 4.0, link.rect.y + link.rect.height / 2.0);
    assert_eq!(
        doc.link_at(x, y).as_deref(),
        Some("https://calloway.test/x")
    );
    assert_eq!(doc.link_at(x, y + 40.0), None);
}

#[test]
fn selection_copies_text() {
    let mut doc = plain("<p>Hello Ada Calloway</p>");
    let para = doc.outline()[0].rect;
    let y = para.y + para.height / 2.0;
    assert!(doc.select_word(para.x + 2.0, y));
    assert_eq!(doc.selected_text().as_deref(), Some("Hello"));
    doc.select_all();
    assert_eq!(doc.selected_text().as_deref(), Some("Hello Ada Calloway"));
    doc.clear_selection();
    assert!(!doc.has_selection());
}

#[test]
fn find_rects_do_not_depend_on_device_scale() {
    let html = build_src_doc("<p>Find the garden here</p>", false);
    let one = BodyDocument::new(&html, Theme::Light, 600.0, 1.0).find("garden");
    let two = BodyDocument::new(&html, Theme::Light, 600.0, 2.0).find("garden");
    let (a, b) = (one[0].rects[0], two[0].rects[0]);
    assert!(
        (a.x - b.x).abs() < 1.0 && (a.y - b.y).abs() < 1.0,
        "{a:?} {b:?}"
    );
    assert!(
        (a.width - b.width).abs() < 1.0 && (a.height - b.height).abs() < 1.0,
        "{a:?} {b:?}"
    );
}

#[test]
fn find_returns_every_match_in_order() {
    let doc = plain("<p>Café and cafe</p><p>CAFÉ again</p>");
    let matches = doc.find("café");
    assert_eq!(matches.len(), 2);
    assert!(matches[0].rects[0].y < matches[1].rects[0].y);
    assert!(doc.find("  ").is_empty());
}

#[test]
fn tiles_cover_the_requested_band() {
    let mut doc = plain(&"<p>Line</p>".repeat(40));
    let before = doc.height();
    let tile = doc.paint_tile(256.0, 256.0, 2.0);
    assert_eq!(doc.scale(), 2.0);
    assert!((doc.height() - before).abs() < 1.0);
    assert_eq!(doc.natural_width(), 600.0);
    assert_eq!((tile.width, tile.height), (1200, 512));
    assert_eq!(tile.bgra.len(), 1200 * 512 * 4);
    assert!(tile.bgra.chunks(4).any(|px| px[3] != 0));
}

#[test]
fn tiles_are_straight_alpha_bgra() {
    let mut px = [40, 80, 120, 128, 10, 20, 30, 255, 0, 0, 0, 0];
    to_straight_bgra(&mut px);
    assert_eq!(px, [239, 159, 80, 128, 30, 20, 10, 255, 0, 0, 0, 0]);
}

#[test]
fn word_and_match_helpers() {
    assert_eq!(word_bounds("Hello, Ada", 1), (0, 5));
    assert_eq!(word_bounds("Hello, Ada", 6), (6, 7));
    assert_eq!(word_bounds("Hello, Ada", 8), (7, 10));
    assert_eq!(
        match_ranges("Café CAFÉ", &['c', 'a', 'f', 'é']),
        [(0, 5), (6, 11)]
    );
}

#[test]
fn the_engine_thread_owns_documents() {
    let (body, metrics) = futures_lite_block(crate::Body::open(
        build_src_doc("<p>Hello Ada</p>", false),
        Theme::Light,
        400.0,
        1.0,
    ))
    .expect("opened");
    assert!(metrics.height > 0.0 && !metrics.designed);
    let wider = futures_lite_block(body.set_width(200.0)).expect("resized");
    assert_eq!(wider.width, 200.0);
    let tile = futures_lite_block(body.paint(0.0, 64.0, 1.0)).expect("tile");
    assert_eq!((tile.width, tile.height), (200, 64));
    assert_eq!(futures_lite_block(body.find("ada".to_owned())).len(), 1);
    assert!(futures_lite_block(body.net()).is_empty());
}

fn futures_lite_block<F: std::future::Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    struct Thread(std::thread::Thread);
    impl Wake for Thread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Thread(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::park();
    }
}

#[test]
fn the_corpus_renders_in_both_themes_without_leaving_memory() {
    let dir = format!("{FIXTURES}/corpus");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    assert!(names.len() >= 30, "{}", names.len());
    for path in names {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let raw = std::fs::read(&path).unwrap();
        let rendered = render_body(
            BodySource::Mime(&raw),
            RenderOptions {
                strip_tracking: true,
                utc_offset_seconds: 0,
            },
        );
        if name.starts_with('d') {
            assert!(rendered.designed, "{name} should be designed");
        } else if name.starts_with('n') {
            assert!(!rendered.designed, "{name} should not be designed");
        }
        for theme in [Theme::Light, Theme::Dark] {
            let doc = BodyDocument::new(&rendered.src_doc, theme, 680.0, 1.0);
            assert!(name.starts_with('h') || doc.height() > 0.0, "{name}");
            for request in doc.net().requests() {
                assert!(
                    request.url.starts_with("data:") || request.url == "about:blank",
                    "{name}: {request:?}"
                );
            }
        }
    }
}

#[test]
fn a_resized_body_is_as_tall_as_one_opened_at_that_width() {
    let html = "<p>Painters are done. The sage green works better than I expected with the \
                oak from the kitchen.</p><p>I left the leftover paint in the storage room, \
                labelled.</p>";
    let open = |width| BodyDocument::new(&build_src_doc(html, false), Theme::Light, width, 2.0);
    let mut doc = open(594.0);
    for width in [330.0, 280.0, 420.0, 594.0] {
        doc.set_width(width);
        assert_eq!(doc.height(), open(width).height(), "{width}");
    }
}
