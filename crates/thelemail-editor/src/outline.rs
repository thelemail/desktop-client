use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use crate::model::{Doc, Node, Para, floor_char};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Point {
    pub key: u64,
    pub offset: usize,
}

impl Point {
    pub fn new(key: u64, offset: usize) -> Self {
        Self { key, offset }
    }
}

#[derive(Clone, Debug)]
pub struct Leaf {
    pub path: Vec<usize>,
    pub para: Arc<Para>,
    pub start16: usize,
    pub len16: usize,
}

impl Leaf {
    pub fn key(&self) -> u64 {
        self.para.key
    }

    pub fn len(&self) -> usize {
        self.para.content.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn text(&self) -> &str {
        self.para.content.text()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Outline {
    leaves: Vec<Leaf>,
    by_key: HashMap<u64, usize>,
    len16: usize,
}

impl Outline {
    pub fn new(doc: &Doc) -> Self {
        let mut outline = Outline::default();
        let mut path = Vec::new();
        outline.walk(doc.children(), &mut path);
        outline.len16 = outline
            .leaves
            .last()
            .map_or(0, |leaf| leaf.start16 + leaf.len16);
        outline
    }

    fn walk(&mut self, nodes: &[Node], path: &mut Vec<usize>) {
        for (index, node) in nodes.iter().enumerate() {
            path.push(index);
            match node {
                Node::Para(para) => {
                    let start16 = self
                        .leaves
                        .last()
                        .map_or(0, |leaf| leaf.start16 + leaf.len16 + 1);
                    self.by_key.insert(para.key, self.leaves.len());
                    self.leaves.push(Leaf {
                        path: path.clone(),
                        para: para.clone(),
                        start16,
                        len16: utf16_len(para.content.text()),
                    });
                }
                Node::Container(container) => self.walk(&container.children, path),
            }
            path.pop();
        }
    }

    pub fn leaves(&self) -> &[Leaf] {
        &self.leaves
    }

    pub fn leaf(&self, index: usize) -> &Leaf {
        &self.leaves[index]
    }

    pub fn index_of(&self, key: u64) -> Option<usize> {
        self.by_key.get(&key).copied()
    }

    pub fn by_key(&self, key: u64) -> Option<&Leaf> {
        self.index_of(key).map(|index| &self.leaves[index])
    }

    pub fn len16(&self) -> usize {
        self.len16
    }

    pub fn start(&self) -> Point {
        Point::new(self.leaves[0].key(), 0)
    }

    pub fn end(&self) -> Point {
        let last = self.leaves.last().expect("a document has a paragraph");
        Point::new(last.key(), last.len())
    }

    pub fn clamp(&self, point: Point) -> Option<Point> {
        let leaf = self.by_key(point.key)?;
        Some(Point::new(point.key, floor_char(leaf.text(), point.offset)))
    }

    pub fn cmp(&self, a: Point, b: Point) -> Ordering {
        let ia = self.index_of(a.key).unwrap_or(0);
        let ib = self.index_of(b.key).unwrap_or(0);
        ia.cmp(&ib).then(a.offset.cmp(&b.offset))
    }

    pub fn ordered(&self, a: Point, b: Point) -> (Point, Point) {
        if self.cmp(a, b) == Ordering::Greater {
            (b, a)
        } else {
            (a, b)
        }
    }

    pub fn to16(&self, point: Point) -> usize {
        let Some(leaf) = self.by_key(point.key) else {
            return 0;
        };
        let offset = floor_char(leaf.text(), point.offset);
        leaf.start16 + utf16_len(&leaf.text()[..offset])
    }

    pub fn from16(&self, offset16: usize) -> Point {
        let offset16 = offset16.min(self.len16);
        let index = self
            .leaves
            .partition_point(|leaf| leaf.start16 + leaf.len16 < offset16)
            .min(self.leaves.len() - 1);
        let leaf = &self.leaves[index];
        let local = offset16.saturating_sub(leaf.start16).min(leaf.len16);
        Point::new(leaf.key(), utf8_offset(leaf.text(), local))
    }

    pub fn range16(&self, a: Point, b: Point) -> Range<usize> {
        let (a, b) = self.ordered(a, b);
        self.to16(a)..self.to16(b)
    }

    pub fn text16(&self, range: Range<usize>) -> String {
        let start = self.from16(range.start);
        let end = self.from16(range.end.max(range.start));
        self.text_between(start, end)
    }

    pub fn text_between(&self, a: Point, b: Point) -> String {
        let (a, b) = self.ordered(a, b);
        let (Some(ia), Some(ib)) = (self.index_of(a.key), self.index_of(b.key)) else {
            return String::new();
        };
        let mut out = String::new();
        for index in ia..=ib {
            let text = self.leaves[index].text();
            let from = if index == ia { a.offset } else { 0 };
            let to = if index == ib { b.offset } else { text.len() };
            if index > ia {
                out.push('\n');
            }
            out.push_str(&text[floor_char(text, from)..floor_char(text, to.max(from))]);
        }
        out
    }

    pub fn before(&self, point: Point) -> Option<Point> {
        let index = self.index_of(point.key)?;
        let prev = self.leaves.get(index.checked_sub(1)?)?;
        Some(Point::new(prev.key(), prev.len()))
    }

    pub fn after(&self, point: Point) -> Option<Point> {
        let index = self.index_of(point.key)?;
        let next = self.leaves.get(index + 1)?;
        Some(Point::new(next.key(), 0))
    }
}

pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

pub fn utf8_offset(text: &str, offset16: usize) -> usize {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        if units + c.len_utf16() > offset16 {
            return index;
        }
        units += c.len_utf16();
    }
    text.len()
}
