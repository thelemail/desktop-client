use std::sync::Arc;

use thelemail_render::{Fragment, FragmentNode, InlineParts, SanitizeOptions, sanitize_fragment};

use crate::model::{BREAK, Image, Inline, Kind, Marks, Node, OBJECT};
use crate::uri::is_allowed_uri;

pub const SIGNATURE_ATTR: &str = "data-thelemail-signature";
pub const SIGNATURE_IMAGE_ATTR: &str = "data-thelemail-sig-image";

pub const INLINE_IMAGE_ATTR: &str = "data-thelemail-inline-image";

fn inline_cid(cid: &str) -> Option<String> {
    let cid = cid.trim();
    let local = cid.strip_suffix(crate::model::INLINE_CID_DOMAIN)?;
    (!local.is_empty() && local.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .then(|| cid.to_owned())
}

pub fn nodes_from_text(text: &str, marks: &Marks) -> Vec<Node> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split('\n')
        .map(|line| Node::para(Inline::from_text(line, marks)))
        .collect()
}

pub fn to_text(nodes: &[Node]) -> String {
    let mut paragraphs = Vec::new();
    collect_text(nodes, &mut paragraphs);
    paragraphs.join("\n\n")
}

fn collect_text(nodes: &[Node], out: &mut Vec<String>) {
    for node in nodes {
        match node {
            Node::Para(para) => out.push(para.content.text().replace(OBJECT, "")),
            Node::Container(container) => collect_text(&container.children, out),
        }
    }
}

pub fn to_html(nodes: &[Node]) -> String {
    crate::html::to_html(nodes)
}

pub fn nodes_from_html(raw: &str) -> Vec<Node> {
    let parts = InlineParts::new();
    let fragment = sanitize_fragment(
        raw,
        &SanitizeOptions {
            inline: &parts,
            strip_tracking: true,
        },
    );
    nodes_from_fragment(&fragment)
}

pub fn nodes_from_fragment(fragment: &Fragment) -> Vec<Node> {
    map_fragment(fragment, Mode::Paste)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Paste,
    Document,
}

pub(crate) fn map_fragment(fragment: &Fragment, mode: Mode) -> Vec<Node> {
    let mut mapper = Mapper {
        mode,
        stack: vec![Frame {
            kind: None,
            children: Vec::new(),
        }],
        inline: Inline::new(),
        marks: Marks::default(),
        space: false,
        space_marks: Marks::default(),
        pre: 0,
    };
    mapper.nodes(&fragment.nodes);
    mapper.flush();
    while mapper.stack.len() > 1 {
        mapper.close();
    }
    mapper.stack.pop().map(|f| f.children).unwrap_or_default()
}

const BLOCKS: [&str; 30] = [
    "p",
    "div",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "pre",
    "section",
    "article",
    "header",
    "footer",
    "main",
    "aside",
    "nav",
    "figure",
    "figcaption",
    "address",
    "center",
    "dl",
    "dt",
    "dd",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "hr",
    "details",
];

const SKIPPED: [&str; 6] = ["head", "title", "script", "style", "template", "noscript"];

struct Frame {
    kind: Option<Kind>,
    children: Vec<Node>,
}

struct Mapper {
    mode: Mode,
    stack: Vec<Frame>,
    inline: Inline,
    marks: Marks,
    space: bool,
    space_marks: Marks,
    pre: usize,
}

impl Mapper {
    fn nodes(&mut self, nodes: &[FragmentNode]) {
        for node in nodes {
            self.node(node);
        }
    }

    fn node(&mut self, node: &FragmentNode) {
        let (tag, children) = match node {
            FragmentNode::Text(text) => {
                self.text(text);
                return;
            }
            FragmentNode::Element { tag, children, .. } => (tag.as_str(), children),
        };
        if SKIPPED.contains(&tag) {
            return;
        }
        match tag {
            "br" => {
                self.space = false;
                self.inline.push_text("\n", &self.marks);
            }
            "img" => {
                if let Some(key) = node.attr(SIGNATURE_IMAGE_ATTR).filter(|k| !k.is_empty()) {
                    self.emit_space();
                    let image = Image {
                        object_key: key.to_owned(),
                        alt: node.attr("alt").unwrap_or_default().to_owned(),
                        width: node.attr("width").map(str::to_owned),
                        content_id: None,
                    };
                    self.inline.push_image(image, &self.marks);
                } else if let Some(cid) = node.attr(INLINE_IMAGE_ATTR).and_then(inline_cid) {
                    self.emit_space();
                    let image = Image {
                        alt: node.attr("alt").unwrap_or_default().to_owned(),
                        width: node.attr("width").map(str::to_owned),
                        ..Image::inline(cid)
                    };
                    self.inline.push_image(image, &self.marks);
                }
            }
            "b" | "strong" | "i" | "em" | "cite" | "dfn" | "u" | "ins" | "span" | "font" => {
                let style = Style::parse(node.attr("style").unwrap_or_default());
                let bold = style.bold.or(matches!(tag, "b" | "strong").then_some(true));
                let italic = style
                    .italic
                    .or(matches!(tag, "i" | "em" | "cite" | "dfn").then_some(true));
                let underline = style
                    .underline
                    .or(matches!(tag, "u" | "ins").then_some(true));
                self.marked(children, |m| {
                    if let Some(bold) = bold {
                        m.bold = bold;
                    }
                    if let Some(italic) = italic {
                        m.italic = italic;
                    }
                    if let Some(underline) = underline {
                        m.underline = underline;
                    }
                });
            }
            "a" => {
                let href = match self.mode {
                    Mode::Paste => node
                        .attr("href")
                        .map(str::trim)
                        .filter(|href| !href.is_empty() && !href.starts_with('#')),
                    Mode::Document => node
                        .attr("href")
                        .filter(|href| !href.is_empty() && is_allowed_uri(href)),
                };
                match href {
                    Some(href) => {
                        let link: Arc<str> = Arc::from(href);
                        self.marked(children, move |m| m.link = Some(link.clone()));
                    }
                    None => self.nodes(children),
                }
            }
            "ul" => self.container(Kind::BulletList, children),
            "ol" => {
                let start = node
                    .attr("start")
                    .and_then(|s| s.trim().parse::<u32>().ok())
                    .unwrap_or(1);
                self.container(Kind::OrderedList { start }, children);
            }
            "li" => self.container(Kind::Item, children),
            "blockquote" => self.container(Kind::Quote, children),
            "div" if node.attr(SIGNATURE_ATTR).is_some() => {
                self.container(Kind::Signature, children)
            }
            "pre" => {
                self.flush();
                self.pre += 1;
                self.nodes(children);
                self.pre -= 1;
                self.flush();
            }
            "td" | "th" if self.mode == Mode::Document => self.nodes(children),
            "p" if self.mode == Mode::Document => {
                self.flush();
                self.nodes(children);
                if self.inline.is_empty() {
                    self.space = false;
                    self.push(Node::para(Inline::new()));
                } else {
                    self.flush();
                }
            }
            "td" | "th" => {
                self.space = true;
                self.nodes(children);
                self.space = true;
            }
            tag if BLOCKS.contains(&tag) => {
                self.flush();
                self.nodes(children);
                self.flush();
            }
            _ => self.nodes(children),
        }
    }

    fn marked(&mut self, children: &[FragmentNode], f: impl Fn(&mut Marks)) {
        let saved = self.marks.clone();
        f(&mut self.marks);
        self.nodes(children);
        self.marks = saved;
    }

    fn text(&mut self, text: &str) {
        if self.pre > 0 {
            let text = text.replace("\r\n", "\n");
            self.inline.push_text(&text, &self.marks);
            return;
        }
        for (index, word) in text.split(is_collapsible).enumerate() {
            if index > 0 {
                if !self.space {
                    self.space_marks = self.marks.clone();
                }
                self.space = true;
            }
            if word.is_empty() {
                continue;
            }
            self.emit_space();
            self.inline.push_text(word, &self.marks);
        }
    }

    fn emit_space(&mut self) {
        if self.space && !self.inline.is_empty() && !self.inline.text().ends_with(BREAK) {
            let marks = match self.mode {
                Mode::Paste => {
                    let before = self.inline.marks_at(self.inline.len());
                    let within =
                        self.space_marks.link == before.link && self.marks.link == before.link;
                    if within {
                        before
                    } else {
                        before.without_link()
                    }
                }
                Mode::Document => self.space_marks.clone(),
            };
            self.inline.push_text(" ", &marks);
        }
        self.space = false;
    }

    fn flush(&mut self) {
        self.space = false;
        if self.inline.is_empty() {
            return;
        }
        let content = std::mem::take(&mut self.inline);
        self.push(Node::para(content));
    }

    fn push(&mut self, node: Node) {
        let frame = self.stack.last_mut().expect("root frame");
        let is_item = node.kind() == Some(Kind::Item);
        match frame.kind {
            Some(kind) if kind.is_list() && !is_item => {
                if node.as_container().is_some()
                    && let Some(Node::Container(last)) = frame.children.last_mut()
                {
                    Arc::make_mut(last).children.push(node);
                    return;
                }
                let children = if node.as_para().is_some() {
                    vec![node]
                } else {
                    vec![Node::para(Inline::new()), node]
                };
                frame.children.push(Node::container(Kind::Item, children));
            }
            Some(kind) if !kind.is_list() && is_item => frame
                .children
                .push(Node::container(Kind::BulletList, vec![node])),
            None if is_item => frame
                .children
                .push(Node::container(Kind::BulletList, vec![node])),
            _ => frame.children.push(node),
        }
    }

    fn container(&mut self, kind: Kind, children: &[FragmentNode]) {
        self.flush();
        self.stack.push(Frame {
            kind: Some(kind),
            children: Vec::new(),
        });
        self.nodes(children);
        self.flush();
        self.close();
    }

    fn close(&mut self) {
        let Some(frame) = self.stack.pop() else {
            return;
        };
        let Some(kind) = frame.kind else {
            return;
        };
        let mut children = frame.children;
        if kind == Kind::Item && !matches!(children.first(), Some(Node::Para(_))) {
            children.insert(0, Node::para(Inline::new()));
        }
        if children.is_empty() {
            return;
        }
        self.push(Node::container(kind, children));
    }
}

fn is_collapsible(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

#[derive(Default)]
struct Style {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
}

impl Style {
    fn parse(css: &str) -> Self {
        let mut style = Style::default();
        for declaration in css.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let value = value.trim().to_ascii_lowercase();
            let value = value.trim_end_matches("!important").trim();
            match property.trim().to_ascii_lowercase().as_str() {
                "font-weight" => {
                    style.bold = Some(match value {
                        "bold" | "bolder" => true,
                        "normal" | "lighter" => false,
                        number => number.parse::<u32>().is_ok_and(|n| n >= 600),
                    });
                }
                "font-style" => style.italic = Some(value == "italic" || value == "oblique"),
                "text-decoration" | "text-decoration-line" => {
                    style.underline = Some(value.split_whitespace().any(|v| v == "underline"));
                }
                _ => {}
            }
        }
        style
    }
}

const CF_HTML_HEADER: &str = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
const CF_HTML_OPEN: &str = "<html><body>\r\n<!--StartFragment-->";
const CF_HTML_CLOSE: &str = "<!--EndFragment-->\r\n</body></html>";

pub fn cf_html(fragment: &str) -> String {
    let start_html = CF_HTML_HEADER.len();
    let start_fragment = start_html + CF_HTML_OPEN.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + CF_HTML_CLOSE.len();
    format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n{CF_HTML_OPEN}{fragment}{CF_HTML_CLOSE}"
    )
}

pub fn cf_html_fragment(raw: &[u8]) -> Option<String> {
    let raw = match raw.iter().position(|b| *b == 0) {
        Some(end) => &raw[..end],
        None => raw,
    };
    let header_end = raw.iter().position(|b| *b == b'<').unwrap_or(raw.len());
    let header = String::from_utf8_lossy(&raw[..header_end]);
    let offset = |name: &str| -> Option<usize> {
        header.lines().find_map(|line| {
            let value = line.strip_prefix(name)?.strip_prefix(':')?;
            value
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|v| *v >= 0)
                .map(|v| v as usize)
        })
    };
    let range = match (offset("StartFragment"), offset("EndFragment")) {
        (Some(start), Some(end)) if start <= end && end <= raw.len() => start..end,
        _ => match (offset("StartHTML"), offset("EndHTML")) {
            (Some(start), Some(end)) if start <= end && end <= raw.len() => start..end,
            _ => header_end..raw.len(),
        },
    };
    let fragment = String::from_utf8_lossy(&raw[range]).into_owned();
    (!fragment.trim().is_empty()).then_some(fragment)
}
