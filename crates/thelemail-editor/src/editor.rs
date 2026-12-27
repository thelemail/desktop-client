use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use crate::boundary::{
    hard_line_start, next_grapheme, next_word_end, prev_grapheme, prev_word_start, word_at,
};
use crate::history::{EditKind, Entry, History};
use crate::linkify::whole_word_links;
use crate::model::{
    BREAK, Container, Doc, Image, Inline, Kind, Marks, Node, OBJECT, Para, floor_char,
};
use crate::outline::{Outline, Point, utf8_offset};
use crate::step::Step;
use crate::uri::{is_allowed_uri, is_space, should_auto_link};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Selection {
    pub anchor: Point,
    pub head: Point,
}

impl Selection {
    pub fn caret(point: Point) -> Self {
        Self {
            anchor: point,
            head: point,
        }
    }

    pub fn new(anchor: Point, head: Point) -> Self {
        Self { anchor, head }
    }

    pub fn is_caret(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Grapheme,
    Word,
    HardLine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Backward,
    Forward,
}

struct Composition {
    key: u64,
    range: Range<usize>,
    before: Selection,
    marks: Marks,
    forward: Vec<Step>,
    inverse: Vec<Step>,
    replaced: bool,
}

pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

pub struct Editor {
    pub(crate) doc: Doc,
    pub(crate) outline: Outline,
    pub(crate) selection: Selection,
    history: History,
    composition: Option<Composition>,
    pub(crate) stored_marks: Option<Marks>,
    pub(crate) revision: u64,
    doc_revision: u64,
    clock: Clock,
}

pub(crate) struct Change {
    pub(crate) doc: Doc,
    pub(crate) outline: Outline,
    forward: Vec<Step>,
    inverse: Vec<Step>,
}

impl Change {
    fn new(doc: &Doc, outline: &Outline) -> Self {
        Self {
            doc: doc.clone(),
            outline: outline.clone(),
            forward: Vec::new(),
            inverse: Vec::new(),
        }
    }

    pub(crate) fn step(&mut self, step: Step) -> bool {
        let Ok((doc, inverse)) = step.apply(&self.doc) else {
            return false;
        };
        self.doc = doc;
        self.outline = Outline::new(&self.doc);
        self.forward.push(step);
        self.inverse.push(inverse);
        true
    }

    fn insert_inline(&mut self, at: Point, content: &Inline) -> Point {
        let Some(leaf) = self.outline.by_key(at.key) else {
            return at;
        };
        let path = leaf.path.clone();
        if self.step(Step::Inline {
            path,
            range: at.offset..at.offset,
            content: content.clone(),
        }) {
            Point::new(at.key, at.offset + content.len())
        } else {
            at
        }
    }

    fn delete(&mut self, a: Point, b: Point) -> Point {
        let (a, b) = self.outline.ordered(a, b);
        if a == b {
            return a;
        }
        let (Some(la), Some(lb)) = (self.outline.by_key(a.key), self.outline.by_key(b.key)) else {
            return a;
        };
        if a.key == b.key {
            let path = la.path.clone();
            self.step(Step::Inline {
                path,
                range: a.offset..b.offset,
                content: Inline::new(),
            });
            return a;
        }
        let pa = la.path.clone();
        let pb = lb.path.clone();
        let depth = pa.iter().zip(&pb).take_while(|(x, y)| x == y).count();
        let container = pa[..depth].to_vec();
        let range = pa[depth]..pb[depth] + 1;
        let mut merged = la.para.content.slice(0..a.offset);
        merged.push_inline(&lb.para.content.slice(b.offset..lb.len()));
        let (b_index, b_parent) = pb.split_last().expect("leaf path");
        let carry = b_parent.len() > depth;
        let carried: Vec<Node> = if carry {
            self.doc
                .children_at(b_parent)
                .map(|siblings| siblings[b_index + 1..].to_vec())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut walk = Rebuild {
            a: a.key,
            b: b.key,
            merged,
            carried,
            carried_parent: carry.then(|| b_parent.to_vec()),
            b_index: *b_index,
            state: State::Before,
        };
        let Some(nodes) = self.doc.children_at(&container) else {
            return a;
        };
        let mut path = container.clone();
        let rebuilt = walk.nodes(&nodes[range.clone()], &mut path, range.start);
        self.step(Step::Nodes {
            path: container,
            range,
            nodes: rebuilt,
        });
        a
    }

    fn autolink(&mut self, key: u64, from: Option<usize>, to: usize) {
        let Some(leaf) = self.outline.by_key(key) else {
            return;
        };
        let path = leaf.path.clone();
        let text: String = leaf
            .text()
            .chars()
            .map(|c| match c {
                BREAK => ' ',
                OBJECT => '\u{2000}',
                c => c,
            })
            .collect();
        let to = floor_char(&text, to);
        if let Some(from) = from {
            let from = floor_char(&text, from.min(to));
            if !text[from..to].chars().next_back().is_some_and(is_space) {
                return;
            }
        }
        let before = &text[..to];
        let Some(word) = before.split(is_space).rfind(|w| !w.is_empty()) else {
            return;
        };
        let Some(base) = before.rfind(word) else {
            return;
        };
        for found in whole_word_links(word) {
            if !is_allowed_uri(&found.value) || !should_auto_link(&found.value) {
                continue;
            }
            let range = base + found.range.start..base + found.range.end;
            let Some(content) = self
                .doc
                .node(&path)
                .and_then(Node::as_para)
                .map(|para| para.content.clone())
            else {
                return;
            };
            if content
                .runs()
                .any(|(r, m)| m.link.is_some() && r.start < range.end && range.start < r.end)
            {
                continue;
            }
            let href: Arc<str> = Arc::from(found.href.as_str());
            let marked = content
                .slice(range.clone())
                .map_marks(0..range.len(), |m| Marks {
                    link: Some(href.clone()),
                    ..m.clone()
                });
            self.step(Step::Inline {
                path: path.clone(),
                range,
                content: marked,
            });
        }
    }

    fn split(&mut self, at: Point, items: bool) -> Point {
        let Some(leaf) = self.outline.by_key(at.key) else {
            return at;
        };
        let content = leaf.para.content.clone();
        let (index, parent) = leaf.path.split_last().expect("leaf path");
        let (index, parent) = (*index, parent.to_vec());
        let left = Node::Para(Arc::new(Para::with_key(
            at.key,
            content.slice(0..at.offset),
        )));
        let right = Para::new(content.slice(at.offset..content.len()));
        let caret = Point::new(right.key, 0);
        let right = Node::Para(Arc::new(right));
        let item = items
            .then(|| self.doc.node(&parent))
            .flatten()
            .and_then(Node::as_container)
            .filter(|c| c.kind == Kind::Item)
            .cloned();
        let ok = match (item, parent.split_last()) {
            (Some(item), Some((item_index, list))) => {
                let mut head = item.children[..index].to_vec();
                head.push(left);
                let mut rest = vec![right];
                rest.extend(item.children[index + 1..].iter().cloned());
                self.step(Step::Nodes {
                    path: list.to_vec(),
                    range: *item_index..*item_index + 1,
                    nodes: vec![
                        Node::Container(Arc::new(Container {
                            key: item.key,
                            kind: Kind::Item,
                            children: head,
                        })),
                        Node::container(Kind::Item, rest),
                    ],
                })
            }
            _ => self.step(Step::Nodes {
                path: parent,
                range: index..index + 1,
                nodes: vec![left, right],
            }),
        };
        if ok { caret } else { at }
    }

    fn paste(&mut self, at: Point, nodes: &[Node]) -> Point {
        let nodes: Vec<Node> = nodes.iter().map(Node::rekeyed).collect();
        match nodes.as_slice() {
            [] => return at,
            [Node::Para(para)] => return self.insert_inline(at, &para.content),
            _ => {}
        }
        let Some(leaf) = self.outline.by_key(at.key) else {
            return at;
        };
        let content = leaf.para.content.clone();
        let (index, parent) = leaf.path.split_last().expect("leaf path");
        let (index, parent) = (*index, parent.to_vec());
        let item_head = index == 0
            && self
                .doc
                .node(&parent)
                .and_then(Node::kind)
                .is_some_and(|kind| kind == Kind::Item);
        let left = content.slice(0..at.offset);
        let right = content.slice(at.offset..content.len());
        let mut out = Vec::new();
        let mut rest = nodes.as_slice();
        if let Some((Node::Para(first), tail)) = rest.split_first() {
            let mut merged = left;
            merged.push_inline(&first.content);
            out.push(Node::Para(Arc::new(Para::with_key(at.key, merged))));
            rest = tail;
        } else if !left.is_empty() || item_head {
            out.push(Node::Para(Arc::new(Para::with_key(at.key, left))));
        }
        let caret = match rest.split_last() {
            Some((Node::Para(last), middle)) => {
                out.extend(middle.iter().cloned());
                let mut merged = last.content.clone();
                let offset = merged.len();
                merged.push_inline(&right);
                let para = Para::new(merged);
                let caret = Point::new(para.key, offset);
                out.push(Node::Para(Arc::new(para)));
                caret
            }
            _ => {
                out.extend(rest.iter().cloned());
                let para = Para::new(right);
                let caret = Point::new(para.key, 0);
                out.push(Node::Para(Arc::new(para)));
                caret
            }
        };
        if self.step(Step::Nodes {
            path: parent,
            range: index..index + 1,
            nodes: out,
        }) {
            caret
        } else {
            at
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Before,
    Inside,
    After,
}

struct Rebuild {
    a: u64,
    b: u64,
    merged: Inline,
    carried: Vec<Node>,
    carried_parent: Option<Vec<usize>>,
    b_index: usize,
    state: State,
}

impl Rebuild {
    fn nodes(&mut self, nodes: &[Node], path: &mut Vec<usize>, base: usize) -> Vec<Node> {
        let skips_tail = self.carried_parent.as_deref() == Some(path.as_slice());
        let mut out = Vec::new();
        for (offset, node) in nodes.iter().enumerate() {
            let index = base + offset;
            if skips_tail && index > self.b_index {
                continue;
            }
            path.push(index);
            match node {
                Node::Para(para) if para.key == self.a => {
                    out.push(Node::Para(Arc::new(Para::with_key(
                        self.a,
                        std::mem::take(&mut self.merged),
                    ))));
                    out.append(&mut self.carried);
                    self.state = State::Inside;
                }
                Node::Para(para) if para.key == self.b => self.state = State::After,
                Node::Para(_) => {
                    if self.state != State::Inside {
                        out.push(node.clone());
                    }
                }
                Node::Container(container) => {
                    let children = self.nodes(&container.children, path, 0);
                    if let Some(children) = normalized(container.kind, children) {
                        out.push(Node::Container(Arc::new(Container {
                            key: container.key,
                            kind: container.kind,
                            children,
                        })));
                    }
                }
            }
            path.pop();
        }
        out
    }
}

fn normalized(kind: Kind, mut children: Vec<Node>) -> Option<Vec<Node>> {
    if children.is_empty() {
        return None;
    }
    if kind == Kind::Item && !matches!(children.first(), Some(Node::Para(_))) {
        children.insert(0, Node::para(Inline::new()));
    }
    Some(children)
}

fn slice_nodes(doc: &Doc, outline: &Outline, a: Point, b: Point) -> Vec<Node> {
    let (a, b) = outline.ordered(a, b);
    let (Some(la), Some(lb)) = (outline.by_key(a.key), outline.by_key(b.key)) else {
        return Vec::new();
    };
    if a.key == b.key {
        return vec![Node::para(la.para.content.slice(a.offset..b.offset))];
    }
    let depth = la
        .path
        .iter()
        .zip(&lb.path)
        .take_while(|(x, y)| x == y)
        .count();
    let range = la.path[depth]..lb.path[depth] + 1;
    let container = &la.path[..depth];
    let Some(nodes) = doc.children_at(container) else {
        return Vec::new();
    };
    let mut state = State::Before;
    let sliced = slice_walk(&nodes[range], a, b, &mut state);
    match doc.node(container).and_then(Node::kind) {
        Some(kind) if kind.is_list() => vec![Node::container(kind, sliced)],
        _ => sliced,
    }
}

fn slice_walk(nodes: &[Node], a: Point, b: Point, state: &mut State) -> Vec<Node> {
    let mut out = Vec::new();
    for node in nodes {
        if *state == State::After {
            break;
        }
        match node {
            Node::Para(para) if para.key == a.key => {
                out.push(Node::para(para.content.slice(a.offset..para.content.len())));
                *state = State::Inside;
            }
            Node::Para(para) if para.key == b.key => {
                out.push(Node::para(para.content.slice(0..b.offset)));
                *state = State::After;
            }
            Node::Para(_) => {
                if *state == State::Inside {
                    out.push(node.rekeyed());
                }
            }
            Node::Container(container) => {
                let children = slice_walk(&container.children, a, b, state);
                if let Some(children) = normalized(container.kind, children) {
                    out.push(Node::container(container.kind, children));
                }
            }
        }
    }
    out
}

pub(crate) fn ensure_trailing(nodes: &mut Vec<Node>) {
    if nodes.last().and_then(Node::as_para).is_none() {
        nodes.push(Node::para(Inline::new()));
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new(Doc::default())
    }
}

impl Editor {
    pub fn new(doc: Doc) -> Self {
        let outline = Outline::new(&doc);
        let selection = Selection::caret(outline.start());
        Self {
            doc,
            outline,
            selection,
            history: History::default(),
            composition: None,
            stored_marks: None,
            revision: 0,
            doc_revision: 0,
            clock: Arc::new(Instant::now),
        }
    }

    pub fn from_html(html: &str) -> Self {
        let mut editor = Self::default();
        editor.set_html(html);
        editor
    }

    pub fn set_html(&mut self, html: &str) {
        let mut nodes = crate::html::parse_html(html);
        ensure_trailing(&mut nodes);
        self.set_doc(Doc::new(nodes));
    }

    pub fn html(&self) -> String {
        crate::html::to_html(self.doc.children())
    }

    pub fn text(&self) -> String {
        crate::html::to_text(self.doc.children())
    }

    pub fn is_empty(&self) -> bool {
        match self.doc.children() {
            [Node::Para(para)] => para.content.is_empty(),
            _ => false,
        }
    }

    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    pub fn doc(&self) -> &Doc {
        &self.doc
    }

    pub fn outline(&self) -> &Outline {
        &self.outline
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn doc_revision(&self) -> u64 {
        self.doc_revision
    }

    fn replace_doc(&mut self, doc: Doc) {
        self.doc = doc;
        self.outline = Outline::new(&self.doc);
        self.revision += 1;
        self.doc_revision += 1;
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn set_doc(&mut self, doc: Doc) {
        self.replace_doc(doc);
        self.selection = Selection::caret(self.outline.start());
        self.history = History::default();
        self.composition = None;
        self.stored_marks = None;
    }

    pub fn set_selection(&mut self, selection: Selection) {
        let (Some(anchor), Some(head)) = (
            self.outline.clamp(selection.anchor),
            self.outline.clamp(selection.head),
        ) else {
            return;
        };
        let next = Selection::new(anchor, head);
        if next != self.selection {
            self.finish_composition();
            self.stored_marks = None;
            self.selection = next;
            self.revision += 1;
        }
    }

    pub fn set_stored_marks(&mut self, marks: Option<Marks>) {
        self.stored_marks = marks;
    }

    pub fn typing_marks(&self) -> Marks {
        if let Some(marks) = &self.stored_marks {
            return marks.clone();
        }
        let (start, _) = self.ordered();
        self.outline
            .by_key(start.key)
            .map(|leaf| leaf.para.content.typing_marks(start.offset))
            .unwrap_or_default()
    }

    pub fn ordered(&self) -> (Point, Point) {
        self.outline
            .ordered(self.selection.anchor, self.selection.head)
    }

    pub fn selected_text(&self) -> String {
        let (a, b) = self.ordered();
        self.outline.text_between(a, b)
    }

    pub fn selected_nodes(&self) -> Vec<Node> {
        let (a, b) = self.ordered();
        if a == b {
            return Vec::new();
        }
        slice_nodes(&self.doc, &self.outline, a, b)
    }

    pub(crate) fn commit(&mut self, mut change: Change, after: Selection, kind: EditKind) {
        if !change.forward.is_empty()
            && change
                .doc
                .children()
                .last()
                .and_then(Node::as_para)
                .is_none()
        {
            let len = change.doc.children().len();
            change.step(Step::Nodes {
                path: Vec::new(),
                range: len..len,
                nodes: vec![Node::para(Inline::new())],
            });
        }
        if change.forward.is_empty() {
            self.set_selection(after);
            return;
        }
        let before = self.selection;
        self.doc = change.doc;
        self.outline = change.outline;
        self.selection = after;
        self.revision += 1;
        self.doc_revision += 1;
        self.history.record(Entry {
            forward: change.forward,
            inverse: change.inverse,
            before,
            after,
            kind,
            at: (self.clock)(),
        });
    }

    pub(crate) fn change(&self) -> Change {
        Change::new(&self.doc, &self.outline)
    }

    fn delete_selection(&self, change: &mut Change) -> Point {
        let (a, b) = self.ordered();
        change.delete(a, b)
    }

    pub fn insert_text(&mut self, text: &str) {
        self.finish_composition();
        if text.contains(['\n', '\r']) {
            self.paste_text(text);
            return;
        }
        let marks = self.typing_marks();
        let content = Inline::from_text(text, &marks);
        let mut change = self.change();
        let at = self.delete_selection(&mut change);
        let caret = change.insert_inline(at, &content);
        change.autolink(caret.key, Some(at.offset), caret.offset);
        self.commit(change, Selection::caret(caret), EditKind::Typing);
        self.stored_marks = None;
    }

    pub fn insert_break(&mut self) {
        self.finish_composition();
        let marks = self.typing_marks().without_link();
        let mut change = self.change();
        let at = self.delete_selection(&mut change);
        let caret = change.insert_inline(at, &Inline::from_text("\n", &marks));
        change.autolink(caret.key, Some(at.offset), caret.offset);
        self.commit(change, Selection::caret(caret), EditKind::Other);
    }

    pub fn split_block(&mut self) {
        self.enter();
    }

    pub(crate) fn split_at(&mut self, items: bool) {
        let (_, end) = self.ordered();
        let marks = self
            .stored_marks
            .clone()
            .or_else(|| (end.offset > 0).then(|| self.typing_marks()));
        let mut change = self.change();
        let at = self.delete_selection(&mut change);
        let caret = change.split(at, items);
        if caret != at {
            change.autolink(at.key, None, usize::MAX);
        }
        self.commit(change, Selection::caret(caret), EditKind::Other);
        self.stored_marks = marks.map(|m| m.without_link());
    }

    pub fn delete(&mut self, direction: Direction, unit: Unit) {
        self.finish_composition();
        let structural = match direction {
            Direction::Backward => self.join_backward(),
            Direction::Forward => self.join_forward(),
        };
        if structural {
            return;
        }
        if !self.selection.is_caret() {
            let mut change = self.change();
            let caret = self.delete_selection(&mut change);
            self.commit(change, Selection::caret(caret), EditKind::Deleting);
            return;
        }
        let from = self.selection.head;
        let to = match direction {
            Direction::Backward => self.step_back(from, unit),
            Direction::Forward => self.step_forward(from, unit),
        };
        self.delete_range(from, to);
    }

    pub fn delete_range(&mut self, a: Point, b: Point) {
        self.finish_composition();
        let mut change = self.change();
        let caret = change.delete(a, b);
        self.commit(change, Selection::caret(caret), EditKind::Deleting);
    }

    pub fn paste_nodes(&mut self, nodes: &[Node]) {
        self.finish_composition();
        let mut change = self.change();
        let at = self.delete_selection(&mut change);
        let caret = change.paste(at, nodes);
        if caret.key == at.key {
            change.autolink(caret.key, Some(at.offset), caret.offset);
        } else {
            change.autolink(at.key, None, usize::MAX);
        }
        self.commit(change, Selection::caret(caret), EditKind::Other);
    }

    pub fn insert_image(&mut self, image: Image) {
        let marks = self.typing_marks().without_link();
        let mut inline = Inline::new();
        inline.push_image(image, &marks);
        self.paste_nodes(&[Node::para(inline)]);
    }

    pub fn remove_inline_image(&mut self, content_id: &str) -> bool {
        let mut spots: Vec<(u64, usize)> = Vec::new();
        self.doc.each_para(|para| {
            let mut images = para.content.images().iter();
            for (offset, _) in para.content.text().match_indices(OBJECT) {
                if images
                    .next()
                    .is_some_and(|i| i.content_id.as_deref() == Some(content_id))
                {
                    spots.push((para.key, offset));
                }
            }
        });
        if spots.is_empty() {
            return false;
        }
        self.finish_composition();
        let mut change = self.change();
        let mut caret = self.selection.head;
        for (key, offset) in spots.into_iter().rev() {
            caret = change.delete(
                Point { key, offset },
                Point {
                    key,
                    offset: offset + OBJECT.len_utf8(),
                },
            );
        }
        self.commit(change, Selection::caret(caret), EditKind::Deleting);
        true
    }

    pub fn paste_text(&mut self, text: &str) {
        let marks = self.typing_marks().without_link();
        let nodes = crate::clipboard::nodes_from_text(text, &marks);
        self.paste_nodes(&nodes);
    }

    pub fn cut(&mut self) -> Vec<Node> {
        let nodes = self.selected_nodes();
        if !nodes.is_empty() {
            self.delete(Direction::Backward, Unit::Grapheme);
        }
        nodes
    }

    pub fn undo(&mut self) -> bool {
        self.finish_composition();
        let Some(entry) = self.history.take_undo() else {
            return false;
        };
        let mut doc = self.doc.clone();
        for step in entry.inverse.iter().rev() {
            match step.apply(&doc) {
                Ok((next, _)) => doc = next,
                Err(_) => {
                    self.history.push_undo(entry);
                    return false;
                }
            }
        }
        self.replace_doc(doc);
        self.selection = entry.before;
        self.history.push_redo(entry);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.finish_composition();
        let Some(entry) = self.history.take_redo() else {
            return false;
        };
        let mut doc = self.doc.clone();
        for step in &entry.forward {
            match step.apply(&doc) {
                Ok((next, _)) => doc = next,
                Err(_) => {
                    self.history.push_redo(entry);
                    return false;
                }
            }
        }
        self.replace_doc(doc);
        self.selection = entry.after;
        self.history.push_undo(entry);
        true
    }

    pub fn step_back(&self, point: Point, unit: Unit) -> Point {
        let Some(leaf) = self.outline.by_key(point.key) else {
            return point;
        };
        if point.offset == 0 {
            return self.outline.before(point).unwrap_or(point);
        }
        let text = leaf.text();
        let offset = match unit {
            Unit::Grapheme => prev_grapheme(text, point.offset),
            Unit::Word => prev_word_start(text, point.offset),
            Unit::HardLine => {
                let start = hard_line_start(text, point.offset);
                if start == point.offset {
                    prev_grapheme(text, point.offset)
                } else {
                    start
                }
            }
        };
        Point::new(point.key, offset)
    }

    pub fn step_forward(&self, point: Point, unit: Unit) -> Point {
        let Some(leaf) = self.outline.by_key(point.key) else {
            return point;
        };
        let text = leaf.text();
        if point.offset >= text.len() {
            return self.outline.after(point).unwrap_or(point);
        }
        let offset = match unit {
            Unit::Grapheme => next_grapheme(text, point.offset),
            Unit::Word => next_word_end(text, point.offset),
            Unit::HardLine => {
                let end = crate::boundary::hard_line_end(text, point.offset);
                if end == point.offset {
                    next_grapheme(text, point.offset)
                } else {
                    end
                }
            }
        };
        Point::new(point.key, offset)
    }

    pub fn word_range(&self, point: Point) -> Selection {
        let Some(leaf) = self.outline.by_key(point.key) else {
            return Selection::caret(point);
        };
        let range = word_at(leaf.text(), point.offset);
        Selection::new(
            Point::new(point.key, range.start),
            Point::new(point.key, range.end),
        )
    }

    pub fn para_range(&self, point: Point) -> Selection {
        let len = self.outline.by_key(point.key).map_or(0, |leaf| leaf.len());
        Selection::new(Point::new(point.key, 0), Point::new(point.key, len))
    }

    pub fn select_all(&mut self) {
        self.set_selection(Selection::new(self.outline.start(), self.outline.end()));
    }

    pub fn marked_point_range(&self) -> Option<(Point, Point)> {
        let composition = self.composition.as_ref()?;
        Some((
            Point::new(composition.key, composition.range.start),
            Point::new(composition.key, composition.range.end),
        ))
    }

    pub fn marked_range16(&self) -> Option<Range<usize>> {
        let (a, b) = self.marked_point_range()?;
        Some(self.outline.range16(a, b))
    }

    pub fn selected_range16(&self) -> (Range<usize>, bool) {
        let reversed = self
            .outline
            .cmp(self.selection.head, self.selection.anchor)
            .is_lt();
        (
            self.outline
                .range16(self.selection.anchor, self.selection.head),
            reversed,
        )
    }

    pub fn set_selected_range16(&mut self, range: Range<usize>) {
        let anchor = self.outline.from16(range.start);
        let head = self.outline.from16(range.end);
        self.set_selection(Selection::new(anchor, head));
    }

    fn target16(&self, range: Option<Range<usize>>) -> (Point, Point) {
        match range {
            Some(range) => (
                self.outline.from16(range.start),
                self.outline.from16(range.end.max(range.start)),
            ),
            None => self.marked_point_range().unwrap_or_else(|| self.ordered()),
        }
    }

    pub fn replace_text16(&mut self, range: Option<Range<usize>>, text: &str) {
        if self.composition.is_none() {
            if let Some(range) = range {
                let (a, b) = self.target16(Some(range));
                self.set_selection(Selection::new(a, b));
            }
            self.insert_text(text);
            return;
        }
        let (a, b) = self.target16(range);
        self.compose(a, b, text, None);
        self.finish_composition();
    }

    pub fn replace_and_mark16(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) {
        let (a, b) = self.target16(range);
        self.compose(a, b, text, selected);
        if self
            .composition
            .as_ref()
            .is_some_and(|c| c.range.is_empty())
        {
            self.finish_composition();
        }
    }

    pub fn unmark(&mut self) {
        self.finish_composition();
    }

    fn compose(&mut self, a: Point, b: Point, text: &str, selected: Option<Range<usize>>) {
        let text: String = text.chars().filter(|c| !matches!(c, '\n' | '\r')).collect();
        let composition = match self.composition.take() {
            Some(composition) => composition,
            None => {
                let marks = self.typing_marks();
                Composition {
                    key: a.key,
                    range: a.offset..a.offset,
                    before: self.selection,
                    marks,
                    replaced: a != b,
                    forward: Vec::new(),
                    inverse: Vec::new(),
                }
            }
        };
        let mut change = self.change();
        let at = change.delete(a, b);
        let content = Inline::from_text(&text, &composition.marks);
        let end = change.insert_inline(at, &content);
        let mut forward = composition.forward;
        let mut inverse = composition.inverse;
        forward.extend(change.forward);
        inverse.extend(change.inverse);
        self.doc = change.doc;
        self.outline = change.outline;
        self.revision += 1;
        self.doc_revision += 1;
        let local = |offset16: usize| at.offset + utf8_offset(&text, offset16);
        self.selection = match selected {
            Some(range) => Selection::new(
                Point::new(at.key, local(range.start)),
                Point::new(at.key, local(range.end.max(range.start))),
            ),
            None => Selection::caret(end),
        };
        self.composition = Some(Composition {
            key: at.key,
            range: at.offset..end.offset,
            before: composition.before,
            marks: composition.marks,
            replaced: composition.replaced,
            forward,
            inverse,
        });
    }

    pub(crate) fn finish_composition(&mut self) {
        let Some(composition) = self.composition.take() else {
            return;
        };
        let untouched = composition.range.is_empty() && !composition.replaced;
        if composition.forward.is_empty() || untouched {
            return;
        }
        self.history.record(Entry {
            forward: composition.forward,
            inverse: composition.inverse,
            before: composition.before,
            after: self.selection,
            kind: EditKind::Typing,
            at: (self.clock)(),
        });
    }

    pub fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    pub fn text16(&self, range: Range<usize>) -> String {
        self.outline.text16(range)
    }

    pub fn len16(&self) -> usize {
        self.outline.len16()
    }
}
