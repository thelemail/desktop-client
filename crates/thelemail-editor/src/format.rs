use std::sync::Arc;

use crate::editor::{Editor, Selection};
use crate::history::EditKind;
use crate::html::parse_signature;
use crate::model::{Doc, Inline, Kind, Marks, Node};
use crate::outline::{Outline, Point, utf8_offset, utf16_len};
use crate::step::Step;
use crate::tree::{self, Range};
use crate::uri::is_allowed_uri;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    Bold,
    Italic,
    Underline,
}

impl MarkKind {
    fn get(self, marks: &Marks) -> bool {
        match self {
            MarkKind::Bold => marks.bold,
            MarkKind::Italic => marks.italic,
            MarkKind::Underline => marks.underline,
        }
    }

    fn with(self, marks: &Marks, on: bool) -> Marks {
        let mut marks = marks.clone();
        match self {
            MarkKind::Bold => marks.bold = on,
            MarkKind::Italic => marks.italic = on,
            MarkKind::Underline => marks.underline = on,
        }
        marks
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Bullet,
    Ordered,
}

impl ListKind {
    fn kind(self) -> Kind {
        match self {
            ListKind::Bullet => Kind::BulletList,
            ListKind::Ordered => Kind::OrderedList { start: 1 },
        }
    }

    fn matches(self, kind: Kind) -> bool {
        tree::same_list(self.kind(), kind)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub link: Option<Arc<str>>,
    pub bullet_list: bool,
    pub ordered_list: bool,
    pub quote: bool,
    pub signature: bool,
}

pub(crate) fn pm_pos(nodes: &[Node], point: Point) -> Option<usize> {
    fn walk(nodes: &[Node], pos: &mut usize, point: Point) -> Option<usize> {
        for node in nodes {
            match node {
                Node::Para(para) => {
                    let text = para.content.text();
                    if para.key == point.key {
                        return Some(*pos + 1 + utf16_len(&text[..point.offset.min(text.len())]));
                    }
                    *pos += utf16_len(text) + 2;
                }
                Node::Container(container) => {
                    *pos += 1;
                    if let Some(found) = walk(&container.children, pos, point) {
                        return Some(found);
                    }
                    *pos += 1;
                }
            }
        }
        None
    }
    walk(nodes, &mut 0, point)
}

pub(crate) fn pm_size(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|node| match node {
            Node::Para(para) => utf16_len(para.content.text()) + 2,
            Node::Container(container) => pm_size(&container.children) + 2,
        })
        .sum()
}

pub(crate) fn pm_point(outline: &Outline, doc: &Doc, pos: usize) -> Point {
    let mut chosen = outline.start();
    for leaf in outline.leaves() {
        let Some(start) = pm_pos(doc.children(), Point::new(leaf.key(), 0)) else {
            continue;
        };
        if pos < start {
            break;
        }
        let offset16 = (pos - start).min(utf16_len(leaf.text()));
        chosen = Point::new(leaf.key(), utf8_offset(leaf.text(), offset16));
    }
    chosen
}

fn units(text: &str) -> usize {
    text.chars().count()
}

impl Editor {
    fn leaf_path(&self, key: u64) -> Option<Vec<usize>> {
        self.outline.by_key(key).map(|leaf| leaf.path.clone())
    }

    fn spans(&self, a: Point, b: Point) -> Vec<(u64, Vec<usize>, std::ops::Range<usize>)> {
        let (Some(first), Some(last)) =
            (self.outline.index_of(a.key), self.outline.index_of(b.key))
        else {
            return Vec::new();
        };
        (first..=last)
            .map(|index| {
                let leaf = self.outline.leaf(index);
                let start = if index == first { a.offset } else { 0 };
                let end = if index == last { b.offset } else { leaf.len() };
                (leaf.key(), leaf.path.clone(), start..end.max(start))
            })
            .collect()
    }

    fn mark_coverage(&self, test: impl Fn(&Marks) -> bool) -> bool {
        let (a, b) = self.ordered();
        let mut total = 0;
        let mut matched = 0;
        for (key, _, range) in self.spans(a, b) {
            let Some(leaf) = self.outline.by_key(key) else {
                continue;
            };
            for (run, marks) in leaf.para.content.runs() {
                let from = run.start.max(range.start);
                let to = run.end.min(range.end);
                if from >= to {
                    continue;
                }
                let n = units(&leaf.text()[from..to]);
                total += n;
                if test(marks) {
                    matched += n;
                }
            }
        }
        total > 0 && matched >= total
    }

    pub fn is_mark_active(&self, kind: MarkKind) -> bool {
        if self.selection.is_caret() {
            return kind.get(&self.typing_marks());
        }
        self.mark_coverage(|m| kind.get(m))
    }

    pub fn current_link(&self) -> Option<Arc<str>> {
        if self.selection.is_caret() {
            return self.typing_marks().link;
        }
        let (a, b) = self.ordered();
        self.spans(a, b).into_iter().find_map(|(key, _, range)| {
            let leaf = self.outline.by_key(key)?;
            leaf.para
                .content
                .runs()
                .find(|(run, m)| m.link.is_some() && run.start < range.end && range.start < run.end)
                .and_then(|(_, m)| m.link.clone())
        })
    }

    fn has_ancestor(&self, path: &[usize], test: impl Fn(Kind) -> bool) -> bool {
        (1..path.len())
            .any(|depth| tree::kind(self.doc.children(), &path[..depth]).is_some_and(&test))
    }

    fn node_active(&self, test: impl Fn(Kind) -> bool + Copy) -> bool {
        let (a, b) = self.ordered();
        let spans = self.spans(a, b);
        !spans.is_empty()
            && spans
                .iter()
                .all(|(_, path, _)| self.has_ancestor(path, test))
    }

    pub fn active(&self) -> Active {
        let link = self
            .is_mark_active_link()
            .then(|| self.current_link())
            .flatten();
        Active {
            bold: self.is_mark_active(MarkKind::Bold),
            italic: self.is_mark_active(MarkKind::Italic),
            underline: self.is_mark_active(MarkKind::Underline),
            link,
            bullet_list: self.node_active(|k| k == Kind::BulletList),
            ordered_list: self.node_active(|k| matches!(k, Kind::OrderedList { .. })),
            quote: self.node_active(|k| k == Kind::Quote),
            signature: self.has_signature(),
        }
    }

    fn is_mark_active_link(&self) -> bool {
        if self.selection.is_caret() {
            return self.typing_marks().link.is_some();
        }
        self.mark_coverage(|m| m.link.is_some())
    }

    fn map_selected_marks(&mut self, f: impl Fn(&Marks) -> Marks) {
        let (a, b) = self.ordered();
        let mut change = self.change();
        for (_, path, range) in self.spans(a, b) {
            if range.is_empty() {
                continue;
            }
            let Some(content) = change
                .doc
                .node(&path)
                .and_then(Node::as_para)
                .map(|p| p.content.clone())
            else {
                continue;
            };
            let marked = content.slice(range.clone()).map_marks(0..range.len(), &f);
            change.step(Step::Inline {
                path,
                range,
                content: marked,
            });
        }
        let after = self.selection;
        self.commit(change, after, EditKind::Other);
    }

    pub fn toggle_mark(&mut self, kind: MarkKind) {
        self.finish_composition();
        let on = !self.is_mark_active(kind);
        if self.selection.is_caret() {
            let marks = kind.with(&self.typing_marks(), on);
            self.stored_marks = Some(marks);
            self.revision += 1;
            return;
        }
        self.map_selected_marks(|m| kind.with(m, on));
    }

    fn link_range(&self, point: Point) -> Option<(Point, Point)> {
        let leaf = self.outline.by_key(point.key)?;
        let runs: Vec<_> = leaf.para.content.runs().collect();
        let at = runs
            .iter()
            .position(|(r, m)| r.start <= point.offset && point.offset < r.end && m.link.is_some())
            .or_else(|| {
                runs.iter().position(|(r, m)| {
                    r.start < point.offset && point.offset <= r.end && m.link.is_some()
                })
            })?;
        let href = runs[at].1.link.clone();
        let mut first = at;
        while first > 0 && runs[first - 1].1.link == href {
            first -= 1;
        }
        let mut last = at;
        while last + 1 < runs.len() && runs[last + 1].1.link == href {
            last += 1;
        }
        Some((
            Point::new(point.key, runs[first].0.start),
            Point::new(point.key, runs[last].0.end),
        ))
    }

    fn extend_to_link(&mut self) {
        let (a, b) = self.ordered();
        let Some((from, to)) = self.link_range(a) else {
            return;
        };
        if self.outline.cmp(from, a).is_le() && self.outline.cmp(to, b).is_ge() {
            self.set_selection(Selection::new(from, to));
        }
    }

    pub fn apply_link(&mut self, url: &str) {
        self.finish_composition();
        self.extend_to_link();
        if url.is_empty() {
            self.unset_link();
            return;
        }
        let scheme = url
            .split_once(':')
            .is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphabetic()));
        let href = if scheme {
            url.to_owned()
        } else {
            format!("https://{url}")
        };
        if !is_allowed_uri(&href) {
            return;
        }
        let href: Arc<str> = Arc::from(href);
        if self.selection.is_caret() {
            let mut marks = self.typing_marks();
            marks.link = Some(href);
            self.stored_marks = Some(marks);
            self.revision += 1;
            return;
        }
        self.map_selected_marks(|m| Marks {
            link: Some(href.clone()),
            ..m.clone()
        });
    }

    fn unset_link(&mut self) {
        if self.selection.is_caret() {
            let caret = self.selection.head;
            let Some((from, to)) = self.link_range(caret) else {
                let mut marks = self.typing_marks();
                marks.link = None;
                self.stored_marks = Some(marks);
                return;
            };
            let saved = self.selection;
            self.selection = Selection::new(from, to);
            self.map_selected_marks(Marks::without_link);
            self.selection = saved;
            return;
        }
        self.map_selected_marks(Marks::without_link);
    }

    fn restructure(
        &mut self,
        f: impl FnOnce(&mut Vec<Node>, &Outline, (Point, Point)) -> bool,
    ) -> bool {
        self.finish_composition();
        let mut root = self.doc.children().to_vec();
        if !f(&mut root, &self.outline, self.ordered()) || Doc::new(root.clone()).check().is_err() {
            return false;
        }
        let len = self.doc.children().len();
        let mut change = self.change();
        if !change.step(Step::Nodes {
            path: Vec::new(),
            range: 0..len,
            nodes: root,
        }) {
            return false;
        }
        let keep = |p: Point| {
            change
                .outline
                .clamp(p)
                .unwrap_or_else(|| change.outline.start())
        };
        let after = Selection::new(keep(self.selection.anchor), keep(self.selection.head));
        self.commit(change, after, EditKind::Other);
        true
    }

    fn paths(root: &[Node], (a, b): (Point, Point)) -> Option<(Vec<usize>, Vec<usize>)> {
        Some((tree::para_path(root, a.key)?, tree::para_path(root, b.key)?))
    }

    pub fn toggle_list(&mut self, list: ListKind) -> bool {
        self.restructure(|root, outline, (a, b)| {
            let Some((pa, pb)) = Self::paths(root, (a, b)) else {
                return false;
            };
            let Some(range) = tree::block_range(root, &pa, &pb, |_| true) else {
                return false;
            };
            let parent_list = (1..pa.len())
                .rev()
                .map(|depth| &pa[..depth])
                .find(|path| tree::kind(root, path).is_some_and(Kind::is_list))
                .map(<[usize]>::to_vec);
            if let Some(list_path) = parent_list {
                let depth = range.parent.len() as isize;
                if depth >= 1 && depth - list_path.len() as isize <= 1 {
                    let kind = tree::kind(root, &list_path).expect("list");
                    if list.matches(kind) {
                        return tree::lift_list_item(root, &pa, &pb);
                    }
                    let (index, parent) = list_path.split_last().expect("list path");
                    let Some(Node::Container(current)) = tree::node(root, &list_path).cloned()
                    else {
                        return false;
                    };
                    tree::children_mut(root, parent)[*index] =
                        Node::Container(Arc::new(crate::model::Container {
                            key: current.key,
                            kind: list.kind(),
                            children: current.children.clone(),
                        }));
                    tree::join_list_around(root, &list_path);
                    return true;
                }
            }
            let mut range = range;
            if !tree::can_wrap(root, &range, list.kind()) {
                let keys: Vec<u64> = match (outline.index_of(a.key), outline.index_of(b.key)) {
                    (Some(first), Some(last)) => {
                        (first..=last).map(|i| outline.leaf(i).key()).collect()
                    }
                    _ => Vec::new(),
                };
                for key in keys {
                    let Some(path) = tree::para_path(root, key) else {
                        continue;
                    };
                    let (index, parent) = path.split_last().expect("leaf path");
                    tree::lift_range(
                        root,
                        &Range {
                            parent: parent.to_vec(),
                            start: *index,
                            end: index + 1,
                        },
                    );
                }
                let Some((pa, pb)) = Self::paths(root, (a, b)) else {
                    return true;
                };
                let Some(next) = tree::block_range(root, &pa, &pb, |_| true) else {
                    return true;
                };
                if !tree::can_wrap(root, &next, list.kind()) {
                    return true;
                }
                range = next;
            }
            tree::wrap_in_list(root, &range, list.kind());
            if let Some(pa) = tree::para_path(root, a.key) {
                let list_path = (1..pa.len())
                    .rev()
                    .map(|depth| pa[..depth].to_vec())
                    .find(|path| tree::kind(root, path).is_some_and(|k| list.matches(k)));
                if let Some(list_path) = list_path {
                    tree::join_list_around(root, &list_path);
                }
            }
            true
        })
    }

    pub fn sink_item(&mut self) -> bool {
        self.restructure(|root, _, ends| {
            Self::paths(root, ends).is_some_and(|(pa, pb)| tree::sink_list_item(root, &pa, &pb))
        })
    }

    pub fn lift_item(&mut self) -> bool {
        self.restructure(|root, _, ends| {
            Self::paths(root, ends).is_some_and(|(pa, pb)| tree::lift_list_item(root, &pa, &pb))
        })
    }

    pub fn toggle_quote(&mut self) -> bool {
        let active = self.node_active(|k| k == Kind::Quote);
        self.restructure(|root, _, ends| {
            let Some((pa, pb)) = Self::paths(root, ends) else {
                return false;
            };
            let Some(range) = tree::block_range(root, &pa, &pb, |_| true) else {
                return false;
            };
            if active {
                return tree::lift_range(root, &range);
            }
            if !tree::can_wrap(root, &range, Kind::Quote) {
                return false;
            }
            tree::wrap(root, &range, Kind::Quote);
            true
        })
    }

    pub(crate) fn enter(&mut self) {
        self.finish_composition();
        let (a, b) = self.ordered();
        let Some(pa) = self.leaf_path(a.key) else {
            return;
        };
        let (index, parent) = pa.split_last().expect("leaf path");
        let (index, parent) = (*index, parent.to_vec());
        let parent_kind = tree::kind(self.doc.children(), &parent);
        let siblings = tree::children(self.doc.children(), &parent).len();
        let empty = a == b && self.outline.by_key(a.key).is_some_and(|l| l.is_empty());
        if a.key == b.key && parent_kind == Some(Kind::Item) {
            if empty && index + 1 == siblings {
                if self.escape_nested_item(&pa) {
                    return;
                }
            } else {
                self.split_at(true);
                return;
            }
        }
        if empty && pa.len() > 1 {
            if index + 1 < siblings && index > 0 {
                let moved = self.restructure(|root, _, _| {
                    let Some(Node::Container(container)) = tree::node(root, &parent).cloned()
                    else {
                        return false;
                    };
                    let before = container.children[..index].to_vec();
                    let after = container.children[index..].to_vec();
                    if !tree::valid(Some(container.kind), &before)
                        || !tree::valid(Some(container.kind), &after)
                    {
                        return false;
                    }
                    let (at, grand) = parent.split_last().expect("container path");
                    tree::children_mut(root, grand).splice(
                        *at..*at + 1,
                        [
                            tree::rebuilt(&container, before),
                            Node::container(container.kind, after),
                        ],
                    );
                    true
                });
                if moved {
                    return;
                }
            }
            let lifted = self.restructure(|root, _, _| {
                tree::lift_range(
                    root,
                    &Range {
                        parent: parent.clone(),
                        start: index,
                        end: index + 1,
                    },
                )
            });
            if lifted {
                return;
            }
        }
        self.split_at(false);
    }

    fn escape_nested_item(&mut self, pa: &[usize]) -> bool {
        if pa.len() < 4 {
            return false;
        }
        let item = &pa[..pa.len() - 1];
        let list = &pa[..pa.len() - 2];
        let outer_item = &pa[..pa.len() - 3];
        let root = self.doc.children();
        if tree::kind(root, outer_item) != Some(Kind::Item)
            || item.last().copied() != Some(tree::children(root, list).len() - 1)
        {
            return false;
        }
        let pa = pa.to_vec();
        self.restructure(|root, _, _| {
            let Some(para) = tree::node(root, &pa).cloned() else {
                return false;
            };
            let (para_index, item_path) = pa.split_last().expect("leaf path");
            tree::children_mut(root, item_path).remove(*para_index);
            let (item_index, list_path) = item_path.split_last().expect("item path");
            if tree::children(root, item_path).is_empty() {
                tree::children_mut(root, list_path).remove(*item_index);
            }
            let (list_index, outer) = list_path.split_last().expect("list path");
            if tree::children(root, list_path).is_empty() {
                tree::children_mut(root, outer).remove(*list_index);
            }
            let (outer_index, outer_list) = outer.split_last().expect("outer item path");
            tree::children_mut(root, outer_list)
                .insert(outer_index + 1, Node::container(Kind::Item, vec![para]));
            true
        })
    }

    pub(crate) fn join_backward(&mut self) -> bool {
        let caret = self.selection.head;
        if !self.selection.is_caret() || caret.offset != 0 {
            return false;
        }
        let Some(path) = self.leaf_path(caret.key) else {
            return false;
        };
        let root = self.doc.children().to_vec();
        let root = root.as_slice();
        let (index, parent) = path.split_last().expect("leaf path");
        let (index, parent) = (*index, parent.to_vec());
        let parent_kind = tree::kind(root, &parent);
        let own = Range {
            parent: parent.clone(),
            start: index,
            end: index + 1,
        };
        if parent_kind == Some(Kind::Item) && index == 0 && self.lift_item() {
            return true;
        }
        if parent_kind == Some(Kind::Quote) && index > 0 {
            return self.restructure(|root, _, _| tree::lift_range(root, &own));
        }
        let Some(depth) = (0..path.len()).rev().find(|&d| path[d] > 0) else {
            if path.len() > 1 {
                self.restructure(|root, _, _| tree::lift_range(root, &own));
            }
            return true;
        };
        let level = path[..depth].to_vec();
        let before = &tree::children(root, &level)[path[depth] - 1];
        let after_is_para = depth == path.len() - 1;
        if after_is_para
            && let Node::Container(quote) = before
            && quote.kind == Kind::Quote
            && let Some(last) = quote.children.last().and_then(Node::as_para)
        {
            let joined = Point::new(last.key, last.content.len());
            let len = self.outline.by_key(caret.key).map_or(0, |l| l.len());
            self.delete_range(joined, caret);
            self.set_selection(Selection::caret(Point::new(last.key, joined.offset + len)));
            return true;
        }
        match (after_is_para, before) {
            (true, Node::Container(b))
                if b.kind == Kind::Signature
                    || (b.kind == Kind::Quote
                        && b.children.last().and_then(Node::as_para).is_none()) =>
            {
                let target = {
                    let mut p = level.clone();
                    p.push(path[depth] - 1);
                    p
                };
                self.restructure(|root, _, _| {
                    let Some(moved) = tree::node(root, &path).cloned() else {
                        return false;
                    };
                    tree::children_mut(root, &level).remove(path[depth]);
                    tree::children_mut(root, &target).push(moved);
                    true
                })
            }
            (false, Node::Para(_)) => self.restructure(|root, _, _| tree::lift_range(root, &own)),
            (false, Node::Container(b))
                if tree::kind(root, &path[..=depth]).is_some_and(|k| k == b.kind) =>
            {
                let at = path[depth];
                self.restructure(|root, _, _| {
                    let siblings = tree::children_mut(root, &level);
                    let (Node::Container(first), Node::Container(second)) =
                        (&siblings[at - 1], &siblings[at])
                    else {
                        return false;
                    };
                    let mut children = first.children.clone();
                    children.extend(second.children.iter().cloned());
                    let joined = tree::rebuilt(first, children);
                    siblings.splice(at - 1..at + 1, [joined]);
                    true
                })
            }
            _ => false,
        }
    }

    pub(crate) fn join_forward(&mut self) -> bool {
        let caret = self.selection.head;
        if !self.selection.is_caret() {
            return false;
        }
        let Some(leaf) = self.outline.by_key(caret.key) else {
            return false;
        };
        if caret.offset != leaf.len() {
            return false;
        }
        let Some(next) = self.outline.after(caret) else {
            return false;
        };
        if next.key == caret.key {
            return false;
        }
        let Some(next_path) = self.leaf_path(next.key) else {
            return false;
        };
        let root = self.doc.children();
        let in_item =
            |path: &[usize]| tree::kind(root, &path[..path.len() - 1]) == Some(Kind::Item);
        if !(in_item(&next_path) && next_path.last() == Some(&0) && !in_item(&leaf.path)) {
            return false;
        }
        self.restructure(|root, _, _| tree::lift_list_item(root, &next_path, &next_path))
    }

    pub fn has_signature(&self) -> bool {
        tree::last_signature(self.doc.children()).is_some()
    }

    fn signature_node(html: &str) -> Option<Node> {
        if html.trim().is_empty() {
            return None;
        }
        let mut nodes = parse_signature(html);
        if nodes.is_empty() {
            nodes.push(Node::para(Inline::new()));
        }
        Some(Node::container(Kind::Signature, nodes))
    }

    fn signature_edit(&mut self, f: impl FnOnce(&mut Vec<Node>) -> bool) -> bool {
        let caret = pm_pos(self.doc.children(), self.ordered().0).unwrap_or(0);
        if !self.restructure(|root, _, _| {
            if !f(root) {
                return false;
            }
            if root.is_empty() {
                root.push(Node::para(Inline::new()));
            }
            true
        }) {
            return false;
        }
        let size = pm_size(self.doc.children());
        let point = pm_point(&self.outline, &self.doc, caret.min(size));
        self.selection = Selection::caret(point);
        self.revision += 1;
        true
    }

    pub fn insert_signature(&mut self, html: &str) -> bool {
        let Some(signature) = Self::signature_node(html) else {
            return false;
        };
        self.signature_edit(|root| {
            match tree::last_signature(root) {
                Some(path) => {
                    let (index, parent) = path.split_last().expect("signature path");
                    tree::children_mut(root, parent)[*index] = signature;
                }
                None => root.push(signature),
            }
            true
        })
    }

    pub fn remove_signature(&mut self) -> bool {
        self.signature_edit(|root| {
            let Some(mut path) = tree::last_signature(root) else {
                return false;
            };
            while let Some((index, parent)) = path.split_last() {
                let parent = parent.to_vec();
                tree::children_mut(root, &parent).remove(*index);
                if parent.is_empty() || !tree::children(root, &parent).is_empty() {
                    break;
                }
                path = parent;
            }
            true
        })
    }

    pub fn seed_signature(&mut self, html: &str) -> bool {
        if !self.is_empty() {
            return false;
        }
        let Some(signature) = Self::signature_node(html) else {
            return false;
        };
        if !self.restructure(|root, _, _| {
            *root = vec![
                Node::para(Inline::new()),
                Node::para(Inline::new()),
                signature,
            ];
            true
        }) {
            return false;
        }
        self.selection = Selection::caret(self.outline.start());
        self.stored_marks = None;
        self.revision += 1;
        true
    }
}
