#[cfg(feature = "editor-bench")]
use std::time::{Duration, Instant};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::zoom::px;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Subscription, Window, div,
};
use thelemail_editor::{Doc, Image, Inline, Kind, Marks, Node};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::editor::{EditorEvent, EditorToolbar, RichEditor, SignatureToggle};
use thelemail_ui::overlay::{LinkDialog, LinkDialogEvent};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

use crate::gallery::{caption, frame_in, section};
use crate::language::Language;
use crate::router::GalleryTab;

const LARGE_CHARS: usize = 100_000;

const SIGNATURE: &str = "<p>Ines <strong>Calloway</strong><br>Calloway &amp; Co</p>";

const DRAFT: &str = "<p>Hi Nora,</p><p>Notes from <a target=\"_blank\" rel=\"noopener noreferrer nofollow\" href=\"https://thelemail.com\">the call</a>:</p><ol><li><p>Budget <strong>approved</strong></p><ul><li><p>travel stays as it is</p></li></ul></li><li><p>Launch moves to <em>March</em></p></li></ol><blockquote class=\"eb-quote\"><p>Keep the scope small.</p></blockquote><p></p><div data-thelemail-signature=\"1\"><p>Ines <strong>Calloway</strong><br>Calloway &amp; Co</p></div><p></p>";

pub struct EditorGallery {
    editor: Entity<RichEditor>,
    link: Entity<LinkDialog>,
    _changed: Subscription,
    _link: Subscription,
    #[cfg(feature = "editor-bench")]
    bench: Option<Bench>,
}

fn marks(bold: bool, italic: bool, underline: bool, link: Option<&str>) -> Marks {
    Marks {
        bold,
        italic,
        underline,
        link: link.map(Into::into),
    }
}

fn sample() -> Doc {
    let mut intro = Inline::from_text("Hi Nora, ", &Marks::default());
    intro.push_text("bold", &marks(true, false, false, None));
    intro.push_text(", ", &Marks::default());
    intro.push_text("italic", &marks(false, true, false, None));
    intro.push_text(", ", &Marks::default());
    intro.push_text("underlined", &marks(false, false, true, None));
    intro.push_text(" and a ", &Marks::default());
    intro.push_text(
        "link",
        &marks(false, false, false, Some("https://thelemail.test")),
    );
    intro.push_text(".\nThis line follows a hard break.", &Marks::default());
    let mut signature = Inline::from_text("Ines Calloway ", &Marks::default());
    signature.push_image(
        Image {
            object_key: "gallery".into(),
            alt: "Calloway".into(),
            width: None,
            content_id: None,
        },
        &Marks::default(),
    );
    Doc::new(vec![
        Node::para(intro),
        Node::text("日本語の入力、拼音输入 and café with dead keys."),
        Node::container(
            Kind::BulletList,
            vec![
                Node::container(Kind::Item, vec![Node::text("First item")]),
                Node::container(
                    Kind::Item,
                    vec![
                        Node::text("Second item"),
                        Node::container(
                            Kind::OrderedList { start: 1 },
                            vec![Node::container(Kind::Item, vec![Node::text("Nested")])],
                        ),
                    ],
                ),
            ],
        ),
        Node::container(Kind::Quote, vec![Node::text("A quoted paragraph.")]),
        Node::text(""),
        Node::container(Kind::Signature, vec![Node::para(signature)]),
    ])
}

fn large() -> Doc {
    const WORDS: [&str; 12] = [
        "the",
        "quarterly",
        "numbers",
        "look",
        "fine",
        "but",
        "the",
        "board",
        "wants",
        "a",
        "second",
        "draft",
    ];
    let mut paragraphs = Vec::new();
    let mut total = 0;
    let mut index = 0;
    while total < LARGE_CHARS {
        let mut text = String::new();
        for _ in 0..(8 + index % 40) {
            text.push_str(WORDS[index % WORDS.len()]);
            text.push(' ');
            index += 1;
        }
        text.push_str(&format!("({}).", paragraphs.len() + 1));
        total += text.chars().count();
        paragraphs.push(Node::text(&text));
    }
    Doc::new(paragraphs)
}

impl EditorGallery {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = RichEditor::new(sample(), cx);
            editor.set_label(m::mail_editor_aria());
            editor.set_placeholder(m::mail_editor_placeholder());
            editor
        });
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let link = cx.new(|cx| LinkDialog::new("editor-gallery-link", window, cx));
        let changed = cx.subscribe_in(
            &editor,
            window,
            |this, _, event: &EditorEvent, window, cx| {
                if let EditorEvent::LinkRequested(current) = event {
                    let current = current.clone();
                    this.link
                        .update(cx, |link, cx| link.show(current, window, cx));
                }
                cx.notify();
            },
        );
        let link_events = cx.subscribe_in(
            &link,
            window,
            |this, _, event: &LinkDialogEvent, window, cx| {
                this.editor.update(cx, |editor, cx| {
                    if let LinkDialogEvent::Apply(value) = event {
                        editor.edit(cx, |e| e.apply_link(value));
                    }
                    editor.focus(window, cx);
                });
                cx.notify();
            },
        );
        #[cfg(feature = "editor-bench")]
        {
            let this = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                this.update(cx, |this, cx| this.start_bench(window, cx))
                    .ok();
            });
        }
        Self {
            editor,
            link,
            _changed: changed,
            _link: link_events,
            #[cfg(feature = "editor-bench")]
            bench: None,
        }
    }

    fn load(&self, doc: Doc, cx: &mut gpui_kit::App) {
        self.editor.update(cx, |editor, cx| editor.set_doc(doc, cx));
    }

    fn load_html(&self, html: &'static str, seed: bool, cx: &mut gpui_kit::App) {
        self.editor.update(cx, |editor, cx| {
            editor.set_html(html, cx);
            if seed {
                editor.edit(cx, |e| {
                    e.seed_signature(SIGNATURE);
                });
            }
        });
    }

    fn action(
        &self,
        id: &'static str,
        label: &'static str,
        theme: &Theme,
        cx: &Context<Self>,
        run: impl Fn(&Self, &mut gpui_kit::App) + 'static,
    ) -> Button {
        let this = cx.entity().downgrade();
        Button::new(id)
            .size(Size::Sm)
            .variant(Variant::Neutral)
            .label(label)
            .theme(*theme)
            .on_click(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    run(this, cx);
                    cx.notify();
                })
                .ok();
            })
    }

    fn column(&self, theme: &Theme, cx: &Context<Self>) -> AnyElement {
        let editor = self.editor.read(cx).editor();
        let doc = editor.doc();
        let mut paragraphs = 0;
        doc.each_para(|_| paragraphs += 1);
        let stats = format!(
            "{} characters, {} paragraphs, undo {}",
            doc.len_chars(),
            paragraphs,
            if editor.history().can_undo() {
                "yes"
            } else {
                "no"
            },
        );
        let buttons = div()
            .flex()
            .gap(px(8.))
            .child(
                self.action("editor-gallery-sample", "Sample", theme, cx, |this, cx| {
                    this.load(sample(), cx)
                }),
            )
            .child(self.action(
                "editor-gallery-new",
                "New message",
                theme,
                cx,
                |this, cx| this.load_html("", true, cx),
            ))
            .child(self.action(
                "editor-gallery-draft",
                "Reopen draft",
                theme,
                cx,
                |this, cx| this.load_html(DRAFT, false, cx),
            ))
            .child(self.action(
                "editor-gallery-large",
                "100k draft",
                theme,
                cx,
                |this, cx| this.load(large(), cx),
            ));
        #[cfg(feature = "editor-bench")]
        let buttons = {
            let bench = cx.entity().downgrade();
            buttons.child(
                Button::new("editor-gallery-bench")
                    .size(Size::Sm)
                    .variant(Variant::Neutral)
                    .label("Typing bench")
                    .theme(*theme)
                    .on_click(move |_, window, cx| {
                        bench
                            .update(cx, |this, cx| this.start_bench(window, cx))
                            .ok();
                    }),
            )
        };
        let signature_on = editor.has_signature();
        let target = self.editor.clone();
        let toolbar = EditorToolbar::new("editor-gallery-toolbar", self.editor.clone()).signature(
            SignatureToggle {
                on: signature_on,
                disabled: false,
                on_toggle: Rc::new(move |on, window, cx| {
                    target.update(cx, |editor, cx| {
                        editor.focus(window, cx);
                        editor.edit(cx, |e| {
                            if on {
                                e.insert_signature(SIGNATURE);
                            } else {
                                e.remove_signature();
                            }
                        });
                    });
                }),
            },
        );
        let html = editor.html();
        let text = editor.text();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(buttons)
            .child(
                div()
                    .w(px(720.))
                    .h(px(560.))
                    .flex()
                    .flex_col()
                    .face(
                        Face::new(theme.color(ColorToken::BgRaised))
                            .edge(theme.color(ColorToken::BorderSoft)),
                    )
                    .overflow_hidden()
                    .child(
                        ScrollArea::vertical("editor-gallery-scroll")
                            .flex_1()
                            .min_h_0()
                            .theme(*theme)
                            .content(|d| d.flex().flex_col().flex_grow(1.0))
                            .child(self.editor.clone()),
                    )
                    .child(toolbar),
            )
            .child(caption(stats, theme))
            .child(caption(format!("html {}", clip(&html)), theme))
            .child(caption(format!("text {:?}", clip(&text)), theme))
            .child(self.link.clone());
        section("Rich text editor", body.into_any_element(), theme).into_any_element()
    }
}

fn clip(value: &str) -> String {
    const MAX: usize = 400;
    match value.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_owned(),
    }
}

impl Render for EditorGallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = *cx.tokens();
        let language = *cx.global::<Language>();
        let body = self.column(&current, cx);
        let mut body = Some(body);
        frame_in(
            GalleryTab::Editor,
            &current,
            language,
            &[current.appearance],
            move |_| body.take().unwrap_or_else(|| div().into_any_element()),
        )
    }
}

#[cfg(feature = "editor-bench")]
struct Bench {
    started: Instant,
    last: Option<Instant>,
    typed: usize,
    frames: Vec<f32>,
    edits: Vec<f32>,
    work: Vec<f32>,
}

#[cfg(feature = "editor-bench")]
const BENCH_FOR: Duration = Duration::from_secs(8);

#[cfg(feature = "editor-bench")]
impl EditorGallery {
    fn start_bench(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load(large(), cx);
        self.editor.update(cx, |editor, cx| {
            editor.focus(window, cx);
            editor.edit(cx, |e| {
                let leaf = e.outline().leaf(e.outline().leaves().len() / 2);
                let point = thelemail_editor::Point::new(leaf.key(), 0);
                e.set_selection(thelemail_editor::Selection::caret(point));
            });
        });
        self.bench = Some(Bench {
            started: Instant::now(),
            last: None,
            typed: 0,
            frames: Vec::with_capacity(2048),
            edits: Vec::with_capacity(2048),
            work: Vec::with_capacity(2048),
        });
        self.bench_tick(window, cx);
    }

    fn bench_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let work = self.editor.read(cx).frame_work();
        let Some(bench) = self.bench.as_mut() else {
            return;
        };
        let now = Instant::now();
        if let Some(last) = bench.last {
            bench.work.push(work.as_secs_f32() * 1000.0);
            bench
                .frames
                .push(now.duration_since(last).as_secs_f32() * 1000.0);
        }
        bench.last = Some(now);
        if now.duration_since(bench.started) >= BENCH_FOR {
            report(bench);
            self.bench = None;
            return;
        }
        let typed = bench.typed;
        bench.typed += 1;
        let edit = Instant::now();
        self.editor.update(cx, |editor, cx| {
            editor.edit(cx, |e| {
                if typed % 60 == 59 {
                    e.split_block();
                } else {
                    e.insert_text(if typed % 6 == 5 { " " } else { "a" });
                }
            })
        });
        if let Some(bench) = self.bench.as_mut() {
            bench.edits.push(edit.elapsed().as_secs_f32() * 1000.0);
        }
        let this = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            this.update(cx, |this, cx| this.bench_tick(window, cx)).ok();
        });
    }
}

#[cfg(feature = "editor-bench")]
fn report(bench: &Bench) {
    fn pct(values: &[f32], p: f32) -> f32 {
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        sorted
            .get(((sorted.len().max(1) - 1) as f32 * p) as usize)
            .copied()
            .unwrap_or_default()
    }
    let budget = 1000.0 / 120.0;
    let over = bench.frames.iter().filter(|f| **f > budget * 1.5).count();
    tracing::info!(
        "editor bench: {} keystrokes into a {} character draft, frame interval p50 {:.2} ms p99 {:.2} ms max {:.2} ms, {} of {} frames over {:.1} ms, edit p50 {:.3} ms p99 {:.3} ms, editor layout and paint p50 {:.2} ms p99 {:.2} ms max {:.2} ms",
        bench.typed,
        LARGE_CHARS,
        pct(&bench.frames, 0.5),
        pct(&bench.frames, 0.99),
        pct(&bench.frames, 1.0),
        over,
        bench.frames.len(),
        budget * 1.5,
        pct(&bench.edits, 0.5),
        pct(&bench.edits, 0.99),
        pct(&bench.work, 0.5),
        pct(&bench.work, 0.99),
        pct(&bench.work, 1.0),
    );
}
