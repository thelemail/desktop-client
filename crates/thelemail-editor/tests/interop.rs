use serde::Deserialize;
use thelemail_editor::{
    Direction, Editor, ListKind, MarkKind, Point, Quote, Selection, Unit, compose_body,
    utf8_offset, utf16_len,
};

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

#[derive(Deserialize)]
struct Op {
    op: String,
    anchor: Option<(usize, usize)>,
    head: Option<(usize, usize)>,
    name: Option<String>,
    text: Option<String>,
    arg: Option<String>,
}

#[derive(Deserialize, PartialEq, Debug)]
struct Sel {
    anchor: (usize, usize),
    head: (usize, usize),
}

#[derive(Deserialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
struct ActiveState {
    bold: bool,
    italic: bool,
    underline: bool,
    link: Option<String>,
    bullet_list: bool,
    ordered_list: bool,
    blockquote: bool,
    signature: bool,
}

#[derive(Deserialize)]
struct Command {
    name: String,
    input: String,
    ops: Vec<Op>,
    html: String,
    text: String,
    selection: Sel,
    active: ActiveState,
}

fn point(editor: &Editor, (leaf, offset16): (usize, usize)) -> Point {
    let leaf = editor.outline().leaf(leaf);
    Point::new(leaf.key(), utf8_offset(leaf.text(), offset16))
}

fn position(editor: &Editor, point: Point) -> (usize, usize) {
    let outline = editor.outline();
    let index = outline.index_of(point.key).unwrap();
    let text = outline.leaf(index).text();
    (index, utf16_len(&text[..point.offset]))
}

fn run(editor: &mut Editor, op: &Op) {
    let arg = op.arg.as_deref().unwrap_or_default();
    match op.op.as_str() {
        "select" => {
            let anchor = point(editor, op.anchor.unwrap());
            let head = point(editor, op.head.unwrap());
            editor.set_selection(Selection::new(anchor, head));
        }
        "type" => {
            for c in op.text.as_deref().unwrap().chars() {
                editor.insert_text(&c.to_string());
            }
        }
        "key" => match op.name.as_deref().unwrap() {
            "Enter" => editor.split_block(),
            "Shift-Enter" => editor.insert_break(),
            "Tab" => {
                editor.sink_item();
            }
            "Shift-Tab" => {
                editor.lift_item();
            }
            "Backspace" => editor.delete(Direction::Backward, Unit::Grapheme),
            "Delete" => editor.delete(Direction::Forward, Unit::Grapheme),
            "Mod-b" => editor.toggle_mark(MarkKind::Bold),
            "Mod-i" => editor.toggle_mark(MarkKind::Italic),
            "Mod-u" => editor.toggle_mark(MarkKind::Underline),
            "Mod-Shift-8" => {
                editor.toggle_list(ListKind::Bullet);
            }
            "Mod-Shift-7" => {
                editor.toggle_list(ListKind::Ordered);
            }
            "Mod-Shift-b" => {
                editor.toggle_quote();
            }
            other => panic!("unknown key {other}"),
        },
        "toggleBold" => editor.toggle_mark(MarkKind::Bold),
        "toggleItalic" => editor.toggle_mark(MarkKind::Italic),
        "toggleUnderline" => editor.toggle_mark(MarkKind::Underline),
        "toggleBulletList" => {
            editor.toggle_list(ListKind::Bullet);
        }
        "toggleOrderedList" => {
            editor.toggle_list(ListKind::Ordered);
        }
        "toggleBlockquote" => {
            editor.toggle_quote();
        }
        "applyLink" => editor.apply_link(arg),
        "seedSignature" => {
            editor.seed_signature(arg);
        }
        "insertSignature" => {
            editor.insert_signature(arg);
        }
        "removeSignature" => {
            editor.remove_signature();
        }
        other => panic!("unknown op {other}"),
    }
}

#[test]
fn commands_match_web() {
    let cases: Vec<Command> = load("commands.json");
    let mut failures = Vec::new();
    for case in &cases {
        let mut editor = Editor::from_html(&case.input);
        for op in &case.ops {
            run(&mut editor, op);
        }
        let selection = editor.selection();
        let got_selection = Sel {
            anchor: position(&editor, selection.anchor),
            head: position(&editor, selection.head),
        };
        let active = editor.active();
        let got_active = ActiveState {
            bold: active.bold,
            italic: active.italic,
            underline: active.underline,
            link: active.link.map(|l| l.to_string()),
            bullet_list: active.bullet_list,
            ordered_list: active.ordered_list,
            blockquote: active.quote,
            signature: active.signature,
        };
        if editor.html() != case.html
            || editor.text() != case.text
            || got_selection != case.selection
            || got_active != case.active
        {
            failures.push(format!(
                "{}\n  want {} {:?} {:?}\n  got  {} {:?} {:?}\n  active want {:?}\n  active got  {:?}",
                case.name,
                case.html,
                case.selection.anchor,
                case.selection.head,
                editor.html(),
                got_selection.anchor,
                got_selection.head,
                case.active,
                got_active
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} failing\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Composed {
    name: String,
    input: String,
    quote_html: Option<String>,
    quote_text: Option<String>,
    html: String,
    text: String,
    body: String,
    body_html: Option<String>,
    sendable: bool,
}

#[test]
fn compose_body_matches_web() {
    let cases: Vec<Composed> = load("compose.json");
    for case in &cases {
        let editor = Editor::from_html(&case.input);
        assert_eq!(editor.html(), case.html, "{}", case.name);
        assert_eq!(editor.text(), case.text, "{}", case.name);
        let quote = match (&case.quote_html, &case.quote_text) {
            (Some(html), Some(text)) => Some(Quote { html, text }),
            _ => None,
        };
        let body = compose_body(&editor, quote);
        assert_eq!(body.text, case.body, "{}", case.name);
        assert_eq!(body.html, case.body_html, "{}", case.name);
        assert_eq!(body.sendable, case.sendable, "{}", case.name);
    }
}
