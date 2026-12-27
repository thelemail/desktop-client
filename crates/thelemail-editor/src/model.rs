use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub const OBJECT: char = '\u{FFFC}';
pub const BREAK: char = '\n';

static NEXT_KEY: AtomicU64 = AtomicU64::new(1);

pub fn next_key() -> u64 {
    NEXT_KEY.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub link: Option<Arc<str>>,
}

impl Marks {
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub fn without_link(&self) -> Self {
        Self {
            link: None,
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub object_key: String,
    pub alt: String,
    pub width: Option<String>,
    pub content_id: Option<String>,
}

pub const INLINE_CID_DOMAIN: &str = "@thelemail.local";

impl Image {
    pub fn inline(content_id: String) -> Self {
        Self {
            object_key: String::new(),
            alt: String::new(),
            width: None,
            content_id: Some(content_id),
        }
    }

    pub fn resource_key(&self) -> String {
        match &self.content_id {
            Some(cid) => format!("cid:{cid}"),
            None => self.object_key.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Run {
    len: usize,
    marks: Marks,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inline {
    text: String,
    runs: Vec<Run>,
    images: Vec<Image>,
}

impl Inline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str, marks: &Marks) -> Self {
        let mut inline = Self::new();
        inline.push_text(text, marks);
        inline
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn images(&self) -> &[Image] {
        &self.images
    }

    pub fn runs(&self) -> impl Iterator<Item = (Range<usize>, &Marks)> {
        let mut start = 0;
        self.runs.iter().map(move |run| {
            let range = start..start + run.len;
            start += run.len;
            (range, &run.marks)
        })
    }

    pub fn push_text(&mut self, text: &str, marks: &Marks) {
        let clean: String = text
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|&c| c != OBJECT && c != '\r' && (c == BREAK || !c.is_control()))
            .collect();
        if clean.is_empty() {
            return;
        }
        self.text.push_str(&clean);
        self.push_run(clean.len(), marks);
    }

    pub fn push_image(&mut self, image: Image, marks: &Marks) {
        self.text.push(OBJECT);
        self.images.push(image);
        self.push_run(OBJECT.len_utf8(), marks);
    }

    pub fn push_inline(&mut self, other: &Inline) {
        self.text.push_str(&other.text);
        self.images.extend(other.images.iter().cloned());
        for run in &other.runs {
            self.push_run(run.len, &run.marks);
        }
    }

    fn push_run(&mut self, len: usize, marks: &Marks) {
        if len == 0 {
            return;
        }
        match self.runs.last_mut() {
            Some(last) if last.marks == *marks => last.len += len,
            _ => self.runs.push(Run {
                len,
                marks: marks.clone(),
            }),
        }
    }

    pub fn image_index(&self, offset: usize) -> usize {
        self.text[..offset].matches(OBJECT).count()
    }

    pub fn image_at(&self, offset: usize) -> Option<&Image> {
        self.text[offset..]
            .starts_with(OBJECT)
            .then(|| self.images.get(self.image_index(offset)))
            .flatten()
    }

    pub fn slice(&self, range: Range<usize>) -> Inline {
        let start = floor_char(&self.text, range.start.min(self.len()));
        let end = floor_char(&self.text, range.end.min(self.len())).max(start);
        let mut out = Inline {
            text: self.text[start..end].to_owned(),
            runs: Vec::new(),
            images: self.images[self.image_index(start)..self.image_index(end)].to_vec(),
        };
        for (run, marks) in self.runs() {
            let from = run.start.max(start);
            let to = run.end.min(end);
            if from < to {
                out.push_run(to - from, marks);
            }
        }
        out
    }

    pub fn replace(&self, range: Range<usize>, with: &Inline) -> Inline {
        let mut out = self.slice(0..range.start);
        out.push_inline(with);
        out.push_inline(&self.slice(range.end..self.len()));
        out
    }

    pub fn marks_at(&self, offset: usize) -> Marks {
        if offset == 0 {
            return self.marks_after(0);
        }
        self.runs()
            .find(|(range, _)| range.start < offset && offset <= range.end)
            .map(|(_, marks)| marks.clone())
            .unwrap_or_default()
    }

    pub fn typing_marks(&self, offset: usize) -> Marks {
        self.marks_at(offset)
    }

    fn marks_after(&self, offset: usize) -> Marks {
        self.runs()
            .find(|(range, _)| range.start <= offset && offset < range.end)
            .map(|(_, marks)| marks.clone())
            .unwrap_or_default()
    }

    pub fn map_marks(&self, range: Range<usize>, f: impl Fn(&Marks) -> Marks) -> Inline {
        let mut out = Inline {
            text: self.text.clone(),
            runs: Vec::new(),
            images: self.images.clone(),
        };
        for (run, marks) in self.runs() {
            let cuts = [
                run.start,
                range.start.clamp(run.start, run.end),
                range.end.clamp(run.start, run.end),
                run.end,
            ];
            for (i, window) in cuts.windows(2).enumerate() {
                let len = window[1] - window[0];
                if i == 1 {
                    out.push_run(len, &f(marks));
                } else {
                    out.push_run(len, marks);
                }
            }
        }
        out
    }
}

pub fn floor_char(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[derive(Clone, Debug)]
pub struct Para {
    pub key: u64,
    pub content: Inline,
}

impl Para {
    pub fn new(content: Inline) -> Self {
        Self {
            key: next_key(),
            content,
        }
    }

    pub fn with_key(key: u64, content: Inline) -> Self {
        Self { key, content }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    BulletList,
    OrderedList { start: u32 },
    Item,
    Quote,
    Signature,
}

impl Kind {
    pub fn is_list(self) -> bool {
        matches!(self, Kind::BulletList | Kind::OrderedList { .. })
    }
}

#[derive(Clone, Debug)]
pub struct Container {
    pub key: u64,
    pub kind: Kind,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug)]
pub enum Node {
    Para(Arc<Para>),
    Container(Arc<Container>),
}

impl Node {
    pub fn para(content: Inline) -> Self {
        Node::Para(Arc::new(Para::new(content)))
    }

    pub fn text(text: &str) -> Self {
        Self::para(Inline::from_text(text, &Marks::default()))
    }

    pub fn container(kind: Kind, children: Vec<Node>) -> Self {
        Node::Container(Arc::new(Container {
            key: next_key(),
            kind,
            children,
        }))
    }

    pub fn key(&self) -> u64 {
        match self {
            Node::Para(para) => para.key,
            Node::Container(container) => container.key,
        }
    }

    pub fn as_para(&self) -> Option<&Arc<Para>> {
        match self {
            Node::Para(para) => Some(para),
            Node::Container(_) => None,
        }
    }

    pub fn as_container(&self) -> Option<&Arc<Container>> {
        match self {
            Node::Container(container) => Some(container),
            Node::Para(_) => None,
        }
    }

    pub fn kind(&self) -> Option<Kind> {
        self.as_container().map(|c| c.kind)
    }

    pub fn rekeyed(&self) -> Node {
        match self {
            Node::Para(para) => Node::para(para.content.clone()),
            Node::Container(container) => Node::container(
                container.kind,
                container.children.iter().map(Node::rekeyed).collect(),
            ),
        }
    }

    pub fn leaf_count(&self) -> usize {
        match self {
            Node::Para(_) => 1,
            Node::Container(container) => container.children.iter().map(Node::leaf_count).sum(),
        }
    }

    pub fn first_para(&self) -> Option<&Arc<Para>> {
        match self {
            Node::Para(para) => Some(para),
            Node::Container(container) => container.children.first()?.first_para(),
        }
    }

    pub fn last_para(&self) -> Option<&Arc<Para>> {
        match self {
            Node::Para(para) => Some(para),
            Node::Container(container) => container.children.last()?.last_para(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Doc {
    children: Arc<Vec<Node>>,
}

impl Default for Doc {
    fn default() -> Self {
        Self::new(vec![Node::para(Inline::new())])
    }
}

impl Doc {
    pub fn new(children: Vec<Node>) -> Self {
        let children = if children.is_empty() {
            vec![Node::para(Inline::new())]
        } else {
            children
        };
        Self {
            children: Arc::new(children),
        }
    }

    pub fn from_text(text: &str) -> Self {
        Self::new(text.split('\n').map(Node::text).collect())
    }

    pub fn children(&self) -> &[Node] {
        &self.children
    }

    pub fn node(&self, path: &[usize]) -> Option<&Node> {
        let (last, parents) = path.split_last()?;
        self.children_at(parents)?.get(*last)
    }

    pub fn children_at(&self, path: &[usize]) -> Option<&[Node]> {
        let mut children: &[Node] = &self.children;
        for &index in path {
            children = &children.get(index)?.as_container()?.children;
        }
        Some(children)
    }

    pub fn edit_children<R>(
        &mut self,
        path: &[usize],
        f: impl FnOnce(&mut Vec<Node>) -> R,
    ) -> Option<R> {
        edit(Arc::make_mut(&mut self.children), path, f)
    }

    pub fn len_chars(&self) -> usize {
        let mut total = 0;
        self.each_para(|para| total += para.content.text().chars().count());
        total
    }

    pub fn inline_content_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.each_para(|p| {
            for image in p.content.images() {
                if let Some(cid) = &image.content_id
                    && !out.contains(cid)
                {
                    out.push(cid.clone());
                }
            }
        });
        out
    }

    pub fn each_para(&self, mut f: impl FnMut(&Arc<Para>)) {
        fn walk(nodes: &[Node], f: &mut impl FnMut(&Arc<Para>)) {
            for node in nodes {
                match node {
                    Node::Para(para) => f(para),
                    Node::Container(container) => walk(&container.children, f),
                }
            }
        }
        walk(&self.children, &mut f);
    }

    pub fn check(&self) -> Result<(), String> {
        let mut keys = HashSet::new();
        check_blocks(&self.children, "doc", &mut keys)
    }

    pub fn describe(&self) -> String {
        describe_nodes(&self.children)
    }
}

fn edit<R>(
    nodes: &mut Vec<Node>,
    path: &[usize],
    f: impl FnOnce(&mut Vec<Node>) -> R,
) -> Option<R> {
    match path.split_first() {
        None => Some(f(nodes)),
        Some((index, rest)) => {
            let Node::Container(container) = nodes.get_mut(*index)? else {
                return None;
            };
            edit(&mut Arc::make_mut(container).children, rest, f)
        }
    }
}

fn check_blocks(nodes: &[Node], parent: &str, keys: &mut HashSet<u64>) -> Result<(), String> {
    if nodes.is_empty() {
        return Err(format!("{parent} is empty"));
    }
    for node in nodes {
        match node {
            Node::Para(para) => {
                if !keys.insert(para.key) {
                    return Err(format!("duplicate key {}", para.key));
                }
                let content = &para.content;
                let covered: usize = content.runs().map(|(r, _)| r.len()).sum();
                if covered != content.len() {
                    return Err("runs do not cover text".into());
                }
                if content.text().matches(OBJECT).count() != content.images().len() {
                    return Err("image count mismatch".into());
                }
            }
            Node::Container(container) => {
                let name = format!("{:?}", container.kind);
                match container.kind {
                    Kind::Item => return Err(format!("item inside {parent}")),
                    Kind::BulletList | Kind::OrderedList { .. } => {
                        if container.children.is_empty() {
                            return Err("empty list".into());
                        }
                        for item in &container.children {
                            let Some(item) = item.as_container().filter(|c| c.kind == Kind::Item)
                            else {
                                return Err("list child is not an item".into());
                            };
                            if !matches!(item.children.first(), Some(Node::Para(_))) {
                                return Err("item does not start with a paragraph".into());
                            }
                            check_blocks(&item.children, "item", keys)?;
                        }
                    }
                    Kind::Quote | Kind::Signature => {
                        check_blocks(&container.children, &name, keys)?
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn describe_nodes(nodes: &[Node]) -> String {
    nodes
        .iter()
        .map(describe_node)
        .collect::<Vec<_>>()
        .join(" ")
}

fn describe_node(node: &Node) -> String {
    match node {
        Node::Para(para) => format!(
            "p({})",
            para.content.text().replace(BREAK, "⏎").replace(OBJECT, "▣")
        ),
        Node::Container(container) => {
            let tag = match container.kind {
                Kind::BulletList => "ul".to_owned(),
                Kind::OrderedList { start: 1 } => "ol".to_owned(),
                Kind::OrderedList { start } => format!("ol{start}"),
                Kind::Item => "li".to_owned(),
                Kind::Quote => "quote".to_owned(),
                Kind::Signature => "sig".to_owned(),
            };
            format!("{tag}[{}]", describe_nodes(&container.children))
        }
    }
}
