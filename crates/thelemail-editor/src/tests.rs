use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::clipboard::{nodes_from_html, nodes_from_text, to_html, to_text};
use crate::format::{ListKind, MarkKind};
use crate::{
    Direction, Doc, Editor, Image, Inline, Kind, Marks, Node, Point, Selection, Step, Unit,
    model::describe_nodes,
};

fn p(text: &str) -> Node {
    Node::text(text)
}

fn li(children: Vec<Node>) -> Node {
    Node::container(Kind::Item, children)
}

fn ul(items: Vec<Node>) -> Node {
    Node::container(Kind::BulletList, items)
}

fn quote(children: Vec<Node>) -> Node {
    Node::container(Kind::Quote, children)
}

fn editor(nodes: Vec<Node>) -> Editor {
    let editor = Editor::new(Doc::new(nodes));
    editor.doc().check().unwrap();
    editor
}

fn at(editor: &Editor, leaf: usize, offset: usize) -> Point {
    Point::new(editor.outline().leaf(leaf).key(), offset)
}

fn caret(editor: &mut Editor, leaf: usize, offset: usize) {
    let point = at(editor, leaf, offset);
    editor.set_selection(Selection::caret(point));
}

fn select(editor: &mut Editor, from: (usize, usize), to: (usize, usize)) {
    let a = at(editor, from.0, from.1);
    let b = at(editor, to.0, to.1);
    editor.set_selection(Selection::new(a, b));
}

fn shape(editor: &Editor) -> String {
    editor.doc().check().unwrap();
    editor.doc().describe()
}

struct Clock(Arc<Mutex<Instant>>);

impl Clock {
    fn install(editor: &mut Editor) -> Self {
        let now = Arc::new(Mutex::new(Instant::now()));
        let shared = now.clone();
        editor.set_clock(Arc::new(move || *shared.lock().unwrap()));
        Clock(now)
    }

    fn advance(&self, ms: u64) {
        *self.0.lock().unwrap() += Duration::from_millis(ms);
    }
}

fn bold() -> Marks {
    Marks {
        bold: true,
        ..Marks::default()
    }
}

fn link(href: &str) -> Marks {
    Marks {
        link: Some(Arc::from(href)),
        ..Marks::default()
    }
}

#[test]
fn inline_slice_and_replace_keep_runs_and_images() {
    let mut inline = Inline::from_text("ab", &Marks::default());
    inline.push_text("cd", &bold());
    inline.push_image(
        Image {
            object_key: "k".into(),
            alt: "logo".into(),
            width: None,
            content_id: None,
        },
        &Marks::default(),
    );
    inline.push_text("ef", &Marks::default());
    let slice = inline.slice(1..3);
    assert_eq!(slice.text(), "bc");
    let runs: Vec<_> = slice.runs().map(|(r, m)| (r, m.bold)).collect();
    assert_eq!(runs, [(0..1, false), (1..2, true)]);
    let tail = inline.slice(4..inline.len());
    assert_eq!(tail.images().len(), 1);
    assert_eq!(tail.image_at(0).unwrap().alt, "logo");
    let replaced = inline.replace(2..4, &Inline::from_text("XY", &Marks::default()));
    assert_eq!(replaced.text(), "abXY\u{FFFC}ef");
    assert_eq!(replaced.runs().count(), 1);
    assert_eq!(replaced.images().len(), 1);
}

#[test]
fn inline_text_drops_object_and_control_characters() {
    let inline = Inline::from_text("a\u{FFFC}b\r\u{7}c\nd", &Marks::default());
    assert_eq!(inline.text(), "abc\nd");
    assert!(inline.images().is_empty());
}

#[test]
fn map_marks_splits_and_merges_runs() {
    let inline = Inline::from_text("hello world", &Marks::default());
    let bolded = inline.map_marks(0..5, |m| Marks {
        bold: true,
        ..m.clone()
    });
    assert_eq!(bolded.runs().count(), 2);
    let plain = bolded.map_marks(0..11, |m| Marks {
        bold: false,
        ..m.clone()
    });
    assert_eq!(plain.runs().count(), 1);
}

#[test]
fn typing_continues_marks_on_the_left_like_tiptap() {
    let mut inline = Inline::from_text("go ", &Marks::default());
    inline.push_text("here", &link("https://e.test"));
    inline.push_text(" now", &Marks::default());
    assert!(inline.typing_marks(5).link.is_some());
    assert!(inline.typing_marks(7).link.is_some());
    assert!(inline.typing_marks(3).link.is_none());
    let mut start = Inline::from_text("link", &link("https://e.test"));
    start.push_text("x", &Marks::default());
    assert!(start.typing_marks(0).link.is_some());
    let bold_end = Inline::from_text("bold", &bold());
    assert!(bold_end.typing_marks(4).bold);
}

#[test]
fn steps_return_exact_inverses() {
    let doc = Doc::new(vec![p("one"), ul(vec![li(vec![p("two")])]), p("three")]);
    let original = doc.describe();
    let step = Step::Inline {
        path: vec![1, 0, 0],
        range: 1..2,
        content: Inline::from_text("WW", &Marks::default()),
    };
    let (next, inverse) = step.apply(&doc).unwrap();
    assert_eq!(next.describe(), "p(one) ul[li[p(tWWo)]] p(three)");
    let (back, _) = inverse.apply(&next).unwrap();
    assert_eq!(back.describe(), original);
    let step = Step::Nodes {
        path: vec![],
        range: 0..2,
        nodes: vec![p("x")],
    };
    let (next, inverse) = step.apply(&doc).unwrap();
    assert_eq!(next.describe(), "p(x) p(three)");
    assert_eq!(inverse.apply(&next).unwrap().0.describe(), original);
    assert_eq!(doc.describe(), original);
}

#[test]
fn invalid_steps_are_refused() {
    let doc = Doc::new(vec![p("héllo")]);
    let split_char = Step::Inline {
        path: vec![0],
        range: 2..2,
        content: Inline::new(),
    };
    assert!(split_char.apply(&doc).is_err());
    let out_of_range = Step::Nodes {
        path: vec![],
        range: 0..3,
        nodes: vec![],
    };
    assert!(out_of_range.apply(&doc).is_err());
    let empty = Step::Nodes {
        path: vec![],
        range: 0..1,
        nodes: vec![],
    };
    assert!(empty.apply(&doc).is_err());
}

#[test]
fn typing_groups_until_a_pause() {
    let mut e = editor(vec![p("")]);
    let clock = Clock::install(&mut e);
    for c in ["h", "e", "y"] {
        e.insert_text(c);
        clock.advance(100);
    }
    clock.advance(1000);
    e.insert_text("!");
    assert_eq!(shape(&e), "p(hey!)");
    assert!(e.undo());
    assert_eq!(shape(&e), "p(hey)");
    assert!(e.undo());
    assert_eq!(shape(&e), "p()");
    assert!(!e.undo());
    assert!(e.redo());
    assert!(e.redo());
    assert_eq!(shape(&e), "p(hey!)");
    assert_eq!(e.selection(), Selection::caret(at(&e, 0, 4)));
}

#[test]
fn moving_the_caret_closes_the_typing_group() {
    let mut e = editor(vec![p("ab")]);
    Clock::install(&mut e);
    caret(&mut e, 0, 2);
    e.insert_text("c");
    caret(&mut e, 0, 0);
    e.insert_text("z");
    assert_eq!(shape(&e), "p(zabc)");
    e.undo();
    assert_eq!(shape(&e), "p(abc)");
}

#[test]
fn deleting_and_typing_are_separate_groups() {
    let mut e = editor(vec![p("abc")]);
    Clock::install(&mut e);
    caret(&mut e, 0, 3);
    e.delete(Direction::Backward, Unit::Grapheme);
    e.insert_text("x");
    e.undo();
    assert_eq!(shape(&e), "p(ab)");
    e.undo();
    assert_eq!(shape(&e), "p(abc)");
}

#[test]
fn new_edit_clears_redo() {
    let mut e = editor(vec![p("")]);
    e.insert_text("a");
    e.undo();
    e.insert_text("b");
    assert!(!e.redo());
    assert_eq!(shape(&e), "p(b)");
}

#[test]
fn backspace_deletes_whole_graphemes() {
    let mut e = editor(vec![p("a👍🏽e\u{301}")]);
    let len = e.outline().leaf(0).len();
    caret(&mut e, 0, len);
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "p(a👍🏽)");
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "p(a)");
}

#[test]
fn word_and_line_deletion() {
    let mut e = editor(vec![p("one two, three\nfour five")]);
    let len = e.outline().leaf(0).len();
    caret(&mut e, 0, len);
    e.delete(Direction::Backward, Unit::Word);
    assert_eq!(shape(&e), "p(one two, three⏎four )");
    e.delete(Direction::Backward, Unit::HardLine);
    assert_eq!(shape(&e), "p(one two, three⏎)");
    e.delete(Direction::Backward, Unit::HardLine);
    assert_eq!(shape(&e), "p(one two, three)");
    caret(&mut e, 0, 0);
    e.delete(Direction::Forward, Unit::Word);
    assert_eq!(shape(&e), "p( two, three)");
}

#[test]
fn backspace_at_paragraph_start_joins() {
    let mut e = editor(vec![p("one"), p("two")]);
    caret(&mut e, 1, 0);
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "p(onetwo)");
    assert_eq!(e.selection(), Selection::caret(at(&e, 0, 3)));
    caret(&mut e, 0, 6);
    e.delete(Direction::Forward, Unit::Grapheme);
    assert_eq!(shape(&e), "p(onetwo)");
}

#[test]
fn delete_across_containers_keeps_the_end_side() {
    let mut e = editor(vec![
        p("intro"),
        quote(vec![p("first"), p("second")]),
        p("outro"),
    ]);
    select(&mut e, (0, 2), (1, 3));
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "p(inst) p(second) p(outro)");
    e.undo();
    assert_eq!(shape(&e), "p(intro) quote[p(first) p(second)] p(outro)");
}

#[test]
fn backspace_at_item_start_lifts_it_with_its_sublist() {
    let mut e = editor(vec![ul(vec![
        li(vec![p("a")]),
        li(vec![p("b"), ul(vec![li(vec![p("c")])])]),
    ])]);
    caret(&mut e, 1, 0);
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "ul[li[p(a)]] p(b) ul[li[p(c)]] p()");
    e.undo();
    assert_eq!(shape(&e), "ul[li[p(a)] li[p(b) ul[li[p(c)]]]]");
}

#[test]
fn deleting_everything_leaves_one_paragraph() {
    let mut e = editor(vec![
        p("a"),
        ul(vec![li(vec![p("b")]), li(vec![p("c")])]),
        quote(vec![p("d")]),
    ]);
    e.select_all();
    e.delete(Direction::Backward, Unit::Grapheme);
    assert_eq!(shape(&e), "p()");
    e.insert_text("x");
    assert_eq!(shape(&e), "p(x)");
}

#[test]
fn enter_splits_paragraphs_and_list_items() {
    let mut e = editor(vec![p("hello"), ul(vec![li(vec![p("ab"), p("more")])])]);
    caret(&mut e, 0, 2);
    e.split_block();
    assert_eq!(shape(&e), "p(he) p(llo) ul[li[p(ab) p(more)]] p()");
    caret(&mut e, 2, 1);
    e.split_block();
    assert_eq!(shape(&e), "p(he) p(llo) ul[li[p(a)] li[p(b) p(more)]] p()");
    e.insert_text("X");
    assert_eq!(shape(&e), "p(he) p(llo) ul[li[p(a)] li[p(Xb) p(more)]] p()");
    e.undo();
    e.undo();
    e.undo();
    assert_eq!(shape(&e), "p(hello) ul[li[p(ab) p(more)]]");
}

#[test]
fn split_keeps_marks_and_typing_follows_them() {
    let mut e = editor(vec![Node::para(Inline::from_text("bold", &bold()))]);
    caret(&mut e, 0, 4);
    e.split_block();
    e.insert_text("x");
    let leaf = e.outline().leaf(1);
    assert!(leaf.para.content.marks_at(1).bold);
}

#[test]
fn hard_break_inserts_newline() {
    let mut e = editor(vec![p("ab")]);
    caret(&mut e, 0, 1);
    e.insert_break();
    assert_eq!(shape(&e), "p(a⏎b)");
    assert_eq!(e.text16(0..e.len16()), "a\nb");
}

#[test]
fn utf16_mapping_round_trips() {
    let e = editor(vec![p("a😀b"), p("日本"), p("")]);
    assert_eq!(e.len16(), 4 + 1 + 2 + 1);
    for offset16 in 0..=e.len16() {
        let point = e.outline().from16(offset16);
        let back = e.outline().to16(point);
        assert!(
            back <= offset16 && offset16 - back <= 1,
            "{offset16} {back}"
        );
    }
    assert_eq!(e.outline().from16(5), at(&e, 1, 0));
    assert_eq!(e.outline().from16(4), at(&e, 0, 6));
    assert_eq!(e.text16(1..6), "😀b\n日");
    assert_eq!(e.outline().from16(100), at(&e, 2, 0));
}

#[test]
fn composition_is_one_undo_step() {
    let mut e = editor(vec![p("x")]);
    Clock::install(&mut e);
    caret(&mut e, 0, 1);
    e.replace_and_mark16(None, "n", Some(1..1));
    e.replace_and_mark16(None, "に", Some(1..1));
    e.replace_and_mark16(None, "にほ", Some(2..2));
    assert_eq!(e.marked_range16(), Some(1..3));
    assert_eq!(shape(&e), "p(xにほ)");
    e.replace_text16(None, "日本");
    assert_eq!(e.marked_range16(), None);
    assert!(!e.is_composing());
    assert_eq!(shape(&e), "p(x日本)");
    assert_eq!(e.selected_range16(), (3..3, false));
    e.undo();
    assert_eq!(shape(&e), "p(x)");
    e.redo();
    assert_eq!(shape(&e), "p(x日本)");
}

#[test]
fn composition_replaces_the_selection_and_can_be_cancelled() {
    let mut e = editor(vec![p("abc")]);
    select(&mut e, (0, 1), (0, 2));
    e.replace_and_mark16(None, "´", None);
    assert_eq!(shape(&e), "p(a´c)");
    e.replace_and_mark16(None, "", None);
    assert_eq!(shape(&e), "p(ac)");
    e.unmark();
    assert_eq!(e.marked_range16(), None);
    e.undo();
    assert_eq!(shape(&e), "p(abc)");
}

#[test]
fn an_abandoned_composition_leaves_nothing_behind() {
    let mut e = editor(vec![p("ab")]);
    Clock::install(&mut e);
    caret(&mut e, 0, 2);
    e.insert_text("c");
    e.replace_and_mark16(None, "zh", Some(2..2));
    e.replace_and_mark16(None, "", Some(0..0));
    assert!(!e.is_composing());
    assert_eq!(e.marked_range16(), None);
    assert_eq!(shape(&e), "p(abc)");
    e.undo();
    assert_eq!(shape(&e), "p(ab)");
}

#[test]
fn moving_the_caret_keeps_what_was_composed() {
    let mut e = editor(vec![p("ab")]);
    caret(&mut e, 0, 2);
    e.replace_and_mark16(None, "に", Some(1..1));
    caret(&mut e, 0, 1);
    assert!(!e.is_composing());
    e.insert_text("Z");
    assert_eq!(shape(&e), "p(aZbに)");
}

#[test]
fn a_pasted_tab_keeps_the_words_apart() {
    let mut e = editor(vec![p("")]);
    e.paste_text("Name\tAmount");
    assert_eq!(shape(&e), "p(Name Amount)");
}

#[test]
fn a_pasted_link_of_several_words_stays_one_link() {
    let html = |raw: &str| to_html(&nodes_from_html(raw));
    let one = html("<p>See <a href=\"https://a.test\">this long link</a> now</p>");
    assert_eq!(one.matches("<a ").count(), 1, "{one}");
    assert!(one.contains(">this long link</a> now"), "{one}");
    let two = html("<p><a href=\"https://a.test\">a</a> <a href=\"https://b.test\">b</a></p>");
    assert!(two.contains(">a</a> <a "), "{two}");
}

#[test]
fn dead_key_composition_commits_composed_character() {
    let mut e = editor(vec![p("caf")]);
    caret(&mut e, 0, 3);
    e.replace_and_mark16(None, "´", Some(1..1));
    e.replace_text16(None, "é");
    assert_eq!(shape(&e), "p(café)");
    e.insert_text("s");
    assert_eq!(shape(&e), "p(cafés)");
}

#[test]
fn replace_text_with_explicit_range() {
    let mut e = editor(vec![p("hello"), p("world")]);
    e.replace_text16(Some(3..8), "p! w");
    assert_eq!(shape(&e), "p(help! wrld)");
}

#[test]
fn set_selected_range16_and_reversed_selection() {
    let mut e = editor(vec![p("ab"), p("cd")]);
    e.set_selected_range16(1..4);
    assert_eq!(e.selected_text(), "b\nc");
    let (a, b) = (at(&e, 1, 1), at(&e, 0, 1));
    e.set_selection(Selection::new(a, b));
    assert_eq!(e.selected_range16(), (1..4, true));
}

#[test]
fn word_movement_and_word_selection() {
    let e = editor(vec![p("hello, big world")]);
    let start = at(&e, 0, 0);
    let one = e.step_forward(start, Unit::Word);
    assert_eq!(one.offset, 5);
    let two = e.step_forward(one, Unit::Word);
    assert_eq!(two.offset, 10);
    assert_eq!(e.step_back(two, Unit::Word).offset, 7);
    let word = e.word_range(at(&e, 0, 8));
    assert_eq!((word.anchor.offset, word.head.offset), (7, 10));
    let edge = e.word_range(at(&e, 0, 5));
    assert_eq!((edge.anchor.offset, edge.head.offset), (0, 5));
    let space = e.word_range(at(&e, 0, 6));
    assert_eq!((space.anchor.offset, space.head.offset), (6, 7));
}

#[test]
fn movement_crosses_paragraphs() {
    let e = editor(vec![p("ab"), p("cd")]);
    assert_eq!(e.step_forward(at(&e, 0, 2), Unit::Grapheme), at(&e, 1, 0));
    assert_eq!(e.step_back(at(&e, 1, 0), Unit::Word), at(&e, 0, 2));
    assert_eq!(e.step_back(at(&e, 0, 0), Unit::Grapheme), at(&e, 0, 0));
}

#[test]
fn paste_plain_text_makes_paragraphs() {
    let mut e = editor(vec![p("startend")]);
    caret(&mut e, 0, 5);
    e.paste_text("one\r\ntwo\nthree");
    assert_eq!(shape(&e), "p(startone) p(two) p(threeend)");
    assert_eq!(e.selection(), Selection::caret(at(&e, 2, 5)));
    e.undo();
    assert_eq!(shape(&e), "p(startend)");
}

#[test]
fn paste_blocks_into_a_list_item() {
    let mut e = editor(vec![ul(vec![li(vec![p("ab")])])]);
    caret(&mut e, 0, 1);
    e.paste_nodes(&[p("x"), quote(vec![p("q")]), p("y")]);
    assert_eq!(shape(&e), "ul[li[p(ax) quote[p(q)] p(yb)]] p()");
}

#[test]
fn paste_list_at_paragraph_start_drops_empty_lead() {
    let mut e = editor(vec![p("")]);
    e.paste_nodes(&[ul(vec![li(vec![p("a")])])]);
    assert_eq!(shape(&e), "ul[li[p(a)]] p()");
}

#[test]
fn pasting_copied_content_keeps_keys_unique() {
    let mut e = editor(vec![p("one"), p("two"), p("three")]);
    select(&mut e, (0, 1), (2, 2));
    let copied = e.selected_nodes();
    assert_eq!(describe_nodes(&copied), "p(ne) p(two) p(th)");
    caret(&mut e, 2, 5);
    e.paste_nodes(&copied);
    assert_eq!(shape(&e), "p(one) p(two) p(threene) p(two) p(th)");
}

#[test]
fn copy_inside_one_container_drops_the_wrapper() {
    let e = {
        let mut e = editor(vec![quote(vec![p("alpha"), p("beta")]), p("after")]);
        select(&mut e, (0, 2), (1, 2));
        e
    };
    assert_eq!(describe_nodes(&e.selected_nodes()), "p(pha) p(be)");
    let mut e = e;
    select(&mut e, (0, 2), (2, 2));
    assert_eq!(
        describe_nodes(&e.selected_nodes()),
        "quote[p(pha) p(beta)] p(af)"
    );
}

#[test]
fn cut_removes_and_returns_the_selection() {
    let mut e = editor(vec![p("hello world")]);
    select(&mut e, (0, 5), (0, 11));
    let cut = e.cut();
    assert_eq!(to_text(&cut), " world");
    assert_eq!(shape(&e), "p(hello)");
}

#[test]
fn copy_serializes_html_and_text() {
    let mut inline = Inline::from_text("a < b ", &Marks::default());
    inline.push_text("bold", &bold());
    inline.push_text("\n", &Marks::default());
    inline.push_text("site", &link("https://e.test/?a=1&b=\"2\""));
    let nodes = vec![
        Node::para(inline),
        ul(vec![li(vec![p("item")])]),
        Node::container(Kind::OrderedList { start: 3 }, vec![li(vec![p("n")])]),
        quote(vec![p("q")]),
    ];
    assert_eq!(
        to_html(&nodes),
        "<p>a &lt; b <strong>bold</strong><br>\
         <a target=\"_blank\" rel=\"noopener noreferrer nofollow\" \
         href=\"https://e.test/?a=1&amp;b=&quot;2&quot;\">site</a></p>\
         <ul><li><p>item</p></li></ul>\
         <ol start=\"3\"><li><p>n</p></li></ol>\
         <blockquote class=\"eb-quote\"><p>q</p></blockquote>"
    );
    assert_eq!(to_text(&nodes), "a < b bold\nsite\n\nitem\n\nn\n\nq");
}

#[test]
fn signature_image_round_trips_through_html() {
    let mut inline = Inline::from_text("Regards ", &Marks::default());
    inline.push_image(
        Image {
            object_key: "obj/1".into(),
            alt: "logo".into(),
            width: Some("120".into()),
            content_id: None,
        },
        &Marks::default(),
    );
    let nodes = vec![Node::container(Kind::Signature, vec![Node::para(inline)])];
    let html = to_html(&nodes);
    assert_eq!(
        html,
        "<div data-thelemail-signature=\"1\"><p>Regards <img data-thelemail-sig-image=\"obj/1\" \
         alt=\"logo\" width=\"120\" src=\"\" class=\"sig-img\"></p></div>"
    );
    let back = nodes_from_html(&html);
    assert_eq!(describe_nodes(&back), "sig[p(Regards ▣)]");
    let image = back[0]
        .first_para()
        .unwrap()
        .content
        .images()
        .first()
        .cloned()
        .unwrap();
    assert_eq!(image.object_key, "obj/1");
    assert_eq!(image.width.as_deref(), Some("120"));
}

#[test]
fn pasted_inline_images_round_trip_through_html_by_content_id() {
    let mut inline = Inline::from_text("Look ", &Marks::default());
    inline.push_image(
        Image::inline("img-0f3a@thelemail.local".into()),
        &Marks::default(),
    );
    let nodes = vec![Node::para(inline)];
    let html = to_html(&nodes);
    assert_eq!(
        html,
        "<p>Look <img data-thelemail-inline-image=\"img-0f3a@thelemail.local\" alt=\"\" \
         src=\"cid:img-0f3a@thelemail.local\"></p>"
    );
    let back = nodes_from_html(&html);
    assert_eq!(describe_nodes(&back), "p(Look ▣)");
    let image = back[0].first_para().unwrap().content.images()[0].clone();
    assert_eq!(
        image.content_id.as_deref(),
        Some("img-0f3a@thelemail.local")
    );
    assert_eq!(image.resource_key(), "cid:img-0f3a@thelemail.local");
    assert_eq!(
        Doc::new(back).inline_content_ids(),
        ["img-0f3a@thelemail.local"]
    );
}

#[test]
fn foreign_content_ids_are_not_taken_as_pasted_images() {
    for cid in [
        "logo@calloway.test",
        "@thelemail.local",
        "a b@thelemail.local",
    ] {
        let nodes = nodes_from_html(&format!(
            "<p>x<img data-thelemail-inline-image=\"{cid}\" src=\"cid:{cid}\"></p>"
        ));
        assert_eq!(describe_nodes(&nodes), "p(x)", "{cid}");
    }
    let nodes = nodes_from_html("<p>x<img src=\"cid:img-1@thelemail.local\"></p>");
    assert_eq!(describe_nodes(&nodes), "p(x)");
}

#[test]
fn an_inserted_image_lands_at_the_caret() {
    let mut editor = Editor::from_html("<p>ab</p>");
    let key = editor.doc().children()[0].key();
    editor.set_selection(Selection::caret(Point { key, offset: 1 }));
    editor.insert_image(Image::inline("img-1@thelemail.local".into()));
    assert_eq!(
        editor.html(),
        "<p>a<img data-thelemail-inline-image=\"img-1@thelemail.local\" alt=\"\" \
         src=\"cid:img-1@thelemail.local\">b</p>"
    );
}

#[test]
fn removing_an_inline_image_drops_every_copy_and_keeps_the_rest() {
    let img = |cid: &str| {
        format!("<img data-thelemail-inline-image=\"{cid}\" alt=\"\" src=\"cid:{cid}\">")
    };
    let a = "img-a@thelemail.local";
    let b = "img-b@thelemail.local";
    let mut editor = Editor::from_html(&format!(
        "<p>x{}y{}</p><ul><li><p>{}z</p></li></ul>",
        img(a),
        img(b),
        img(a)
    ));
    assert!(editor.remove_inline_image(a));
    assert_eq!(
        editor.html(),
        format!("<p>xy{}</p><ul><li><p>z</p></li></ul><p></p>", img(b))
    );
    assert_eq!(editor.doc().inline_content_ids(), [b]);
    assert!(!editor.remove_inline_image(a));
    assert!(editor.undo());
    assert_eq!(editor.doc().inline_content_ids(), [a, b]);
}

fn pasted(html: &str) -> String {
    let nodes = nodes_from_html(html);
    Doc::new(nodes.clone()).check().unwrap();
    describe_nodes(&nodes)
}

#[test]
fn paste_mapping_corpus() {
    let cases = [
        ("plain", "just text", "p(just text)"),
        ("paragraphs", "<p>one</p><p>two</p>", "p(one) p(two)"),
        (
            "whitespace collapses",
            "<p>  a \n\t b  </p>\n<p>\n c</p>",
            "p(a b) p(c)",
        ),
        ("br", "<p>a<br>b<br></p>", "p(a⏎b⏎)"),
        (
            "divs",
            "<div>a</div><div><div>b</div>c</div>",
            "p(a) p(b) p(c)",
        ),
        ("headings", "<h1>Title</h1><p>body</p>", "p(Title) p(body)"),
        (
            "lists",
            "<ul><li>a</li><li>b<ol start=\"4\"><li>c</li></ol></li></ul>",
            "ul[li[p(a)] li[p(b) ol4[li[p(c)]]]]",
        ),
        (
            "list items wrap paragraphs",
            "<ul><li><p>a</p><p>b</p></li></ul>",
            "ul[li[p(a) p(b)]]",
        ),
        (
            "stray nested list joins previous item",
            "<ul><li>a</li><ul><li>b</li></ul></ul>",
            "ul[li[p(a) ul[li[p(b)]]]]",
        ),
        ("orphan li", "<li>x</li>", "ul[li[p(x)]]"),
        ("empty li", "<ul><li></li></ul>", "ul[li[p()]]"),
        (
            "blockquote",
            "<blockquote><p>q</p>tail</blockquote>",
            "quote[p(q) p(tail)]",
        ),
        (
            "empty blocks vanish",
            "<p></p><div> </div><blockquote></blockquote>",
            "",
        ),
        (
            "table cells",
            "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>",
            "p(a b) p(c)",
        ),
        ("pre keeps newlines", "<pre>a\n  b</pre>", "p(a⏎  b)"),
        (
            "plain images dropped",
            "<p>a<img src=\"https://e.test/x.png\" alt=\"x\">b</p>",
            "p(ab)",
        ),
    ];
    for (name, html, expected) in cases {
        assert_eq!(pasted(html), expected, "{name}");
    }
}

#[test]
fn paste_maps_marks_and_links() {
    let nodes = nodes_from_html(
        "<p><b>b</b><i>i</i><u>u</u><a href=\" https://e.test \">l</a>\
         <strong><em>both</em></strong><a href=\"#top\">anchor</a></p>",
    );
    let para = nodes[0].first_para().unwrap();
    let runs: Vec<(String, bool, bool, bool, Option<String>)> = para
        .content
        .runs()
        .map(|(range, m)| {
            (
                para.content.text()[range].to_owned(),
                m.bold,
                m.italic,
                m.underline,
                m.link.as_deref().map(str::to_owned),
            )
        })
        .collect();
    assert_eq!(
        runs,
        [
            ("b".into(), true, false, false, None),
            ("i".into(), false, true, false, None),
            ("u".into(), false, false, true, None),
            (
                "l".into(),
                false,
                false,
                false,
                Some("https://e.test".into())
            ),
            ("both".into(), true, true, false, None),
            ("anchor".into(), false, false, false, None),
        ]
    );
}

#[test]
fn paste_reads_inline_css_from_google_docs() {
    let html = "<meta charset=\"utf-8\"><b style=\"font-weight:normal;\" id=\"docs-internal-guid-1\">\
        <p><span style=\"font-weight:400;\">plain </span><span style=\"font-weight:700;\">bold</span>\
        <span style=\"font-style:italic;text-decoration:underline;\">iu</span></p></b>";
    let nodes = nodes_from_html(html);
    let para = nodes[0].first_para().unwrap();
    let runs: Vec<(String, bool, bool, bool)> = para
        .content
        .runs()
        .map(|(range, m)| {
            (
                para.content.text()[range].to_owned(),
                m.bold,
                m.italic,
                m.underline,
            )
        })
        .collect();
    assert_eq!(
        runs,
        [
            ("plain ".into(), false, false, false),
            ("bold".into(), true, false, false),
            ("iu".into(), false, true, true),
        ]
    );
}

#[test]
fn hostile_paste_keeps_no_script_text_or_active_links() {
    let nodes = nodes_from_html(
        "<p>safe<script>alert(1)</script><style>p{color:red}</style>\
         <a href=\"javascript:alert(1)\">x</a><img src=x onerror=alert(1)></p>",
    );
    let text = to_text(&nodes);
    assert!(!text.contains("alert"), "{text}");
    assert!(!text.contains("color"), "{text}");
    let html = to_html(&nodes);
    assert!(!html.contains("javascript"), "{html}");
    assert!(!html.contains("onerror"), "{html}");
}

#[test]
fn plain_text_nodes_keep_marks() {
    let nodes = nodes_from_text("a\nb", &bold());
    assert_eq!(describe_nodes(&nodes), "p(a) p(b)");
    assert!(nodes[1].first_para().unwrap().content.marks_at(1).bold);
}

struct Lcg(Cell<u64>);

impl Lcg {
    fn next(&self, bound: usize) -> usize {
        let v = self
            .0
            .get()
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0.set(v);
        ((v >> 33) as usize) % bound.max(1)
    }
}

fn random_point(e: &Editor, rng: &Lcg) -> Point {
    let leaves = e.outline().leaves();
    let leaf = &leaves[rng.next(leaves.len())];
    let text = leaf.text();
    let mut offset = rng.next(text.len() + 1);
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    Point::new(leaf.key(), offset)
}

#[test]
fn random_edits_keep_the_schema_and_undo_to_the_start() {
    for seed in 1..=40u64 {
        let rng = Lcg(Cell::new(seed));
        let mut e = editor(vec![
            p("alpha beta"),
            ul(vec![
                li(vec![p("one"), ul(vec![li(vec![p("deep")])])]),
                li(vec![p("two")]),
            ]),
            quote(vec![p("quoted 日本"), p("more 😀")]),
            Node::container(Kind::Signature, vec![p("sig")]),
            p("end"),
        ]);
        let initial = shape(&e);
        let mut snapshots = vec![initial.clone()];
        for _ in 0..60 {
            let a = random_point(&e, &rng);
            let b = random_point(&e, &rng);
            e.set_selection(Selection::new(a, b));
            match rng.next(18) {
                0 => e.insert_text("xy"),
                1 => e.delete(Direction::Backward, Unit::Grapheme),
                2 => e.delete(Direction::Forward, Unit::Word),
                3 => e.split_block(),
                4 => e.insert_break(),
                5 => {
                    let copied = e.selected_nodes();
                    let target = random_point(&e, &rng);
                    e.set_selection(Selection::caret(target));
                    e.paste_nodes(&copied);
                }
                6 => e.paste_text("l1\nl2"),
                7 => {
                    e.replace_and_mark16(None, "k", None);
                    e.replace_and_mark16(None, "か", None);
                    e.replace_text16(None, "火");
                }
                8 => {
                    let html = to_html(&e.selected_nodes());
                    e.paste_nodes(&nodes_from_html(&html));
                }
                9 => e.toggle_mark(MarkKind::Bold),
                10 => {
                    e.toggle_list(ListKind::Bullet);
                }
                11 => {
                    e.toggle_list(ListKind::Ordered);
                }
                12 => {
                    e.sink_item();
                }
                13 => {
                    e.lift_item();
                }
                14 => {
                    e.toggle_quote();
                }
                15 => e.apply_link(if rng.next(2) == 0 { "" } else { "e.test" }),
                16 => {
                    e.insert_signature("<p>Ada <b>C</b></p>");
                }
                _ => {
                    e.remove_signature();
                }
            }
            let now = shape(&e);
            assert!(
                e.outline().by_key(e.selection().head.key).is_some(),
                "seed {seed}: selection lost"
            );
            snapshots.push(now);
            e.set_selection(Selection::caret(e.outline().start()));
        }
        while e.undo() {}
        assert_eq!(shape(&e), initial, "seed {seed}");
        while e.redo() {}
        assert_eq!(&shape(&e), snapshots.last().unwrap(), "seed {seed}");
    }
}

#[test]
fn large_draft_edits_stay_cheap() {
    let paragraphs: Vec<Node> = (0..2000)
        .map(|i| p(&format!("Paragraph {i} with some ordinary words in it.")))
        .collect();
    let mut e = editor(paragraphs);
    assert!(e.doc().len_chars() >= 90_000);
    caret(&mut e, 1000, 5);
    let started = Instant::now();
    for _ in 0..100 {
        e.insert_text("a");
    }
    let per_key = started.elapsed() / 100;
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(20)
    } else {
        Duration::from_millis(2)
    };
    assert!(per_key < budget, "{per_key:?} per keystroke");
}

#[test]
fn cf_html_offsets_point_at_the_fragment() {
    use crate::clipboard::{cf_html, cf_html_fragment};
    let fragment = "<p>caf\u{e9} <strong>日本</strong></p>";
    let encoded = cf_html(fragment);
    let field = |name: &str| -> usize {
        let line = encoded.lines().find(|l| l.starts_with(name)).unwrap();
        line[name.len() + 1..].parse().unwrap()
    };
    let start = field("StartFragment");
    let end = field("EndFragment");
    assert_eq!(&encoded[start..end], fragment);
    assert_eq!(
        &encoded[field("StartHTML")..field("EndHTML")],
        &encoded[encoded.find("<html>").unwrap()..]
    );
    let mut bytes = encoded.into_bytes();
    bytes.push(0);
    bytes.extend_from_slice(b"garbage");
    assert_eq!(cf_html_fragment(&bytes).as_deref(), Some(fragment));
}

#[test]
fn cf_html_from_other_apps_and_bad_headers() {
    use crate::clipboard::cf_html_fragment;
    let html = "<html><body><!--StartFragment--><b>x</b><!--EndFragment--></body></html>";
    let header = "Version:1.0\r\nStartHTML:-1\r\nEndHTML:-1\r\nStartFragment:";
    let header_len = header.len() + 10 + "\r\nEndFragment:".len() + 10 + 2;
    let start = header_len + "<html><body><!--StartFragment-->".len();
    let raw = format!(
        "{header}{start:010}\r\nEndFragment:{:010}\r\n{html}",
        start + "<b>x</b>".len()
    );
    assert_eq!(
        cf_html_fragment(raw.as_bytes()).as_deref(),
        Some("<b>x</b>")
    );
    let broken = "Version:0.9\r\nStartFragment:99999\r\nEndFragment:5\r\n<p>whole</p>";
    assert_eq!(
        cf_html_fragment(broken.as_bytes()).as_deref(),
        Some("<p>whole</p>")
    );
    assert_eq!(cf_html_fragment(b"Version:0.9\r\n"), None);
}
