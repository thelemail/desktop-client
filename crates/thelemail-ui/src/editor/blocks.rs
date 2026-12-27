use std::ops::Range;

use gpui_kit::base::text::editor_host::{
    BlockNode, ImageNode, InlineNode, LinkMark, Paragraph, TextMark,
};
use gpui_kit::{Pixels, SharedUri, Size};
use thelemail_editor::{Inline, Kind, Marks, Node, OBJECT, Para};

pub type Sizer<'a> = dyn FnMut(&str) -> Option<Size<Pixels>> + 'a;

pub const IMAGE_SCHEME: &str = "thelemail-sig:";

pub fn block(node: &Node, size: &mut Sizer) -> BlockNode {
    match node {
        Node::Para(para) => BlockNode::Paragraph(paragraph(para, size)),
        Node::Container(container) => {
            let children = container
                .children
                .iter()
                .map(|child| block(child, size))
                .collect();
            match container.kind {
                Kind::BulletList => BlockNode::List {
                    children,
                    ordered: false,
                    start: None,
                    span: None,
                },
                Kind::OrderedList { start } => BlockNode::List {
                    children,
                    ordered: true,
                    start: Some(start),
                    span: None,
                },
                Kind::Item => BlockNode::ListItem {
                    children,
                    spread: false,
                    checked: None,
                    task_marker: None,
                    span: None,
                },
                Kind::Quote => BlockNode::Blockquote {
                    children,
                    span: None,
                },
                Kind::Signature => BlockNode::Root {
                    children,
                    span: None,
                },
            }
        }
    }
}

fn paragraph(para: &Para, size: &mut Sizer) -> Paragraph {
    let content = &para.content;
    let mut out = Paragraph::default();
    let mut images = content.images().iter();
    let mut start = 0;
    let text = content.text();
    for (index, _) in text.match_indices(OBJECT) {
        if index > start {
            out.push(segment(content, start..index));
        }
        if let Some(image) = images.next() {
            let mut node = ImageNode::default();
            let key = image.resource_key();
            if let Some(size) = size(&key) {
                node.width = Some(size.width.into());
                node.height = Some(size.height.into());
            }
            node.url = SharedUri::from(format!("{IMAGE_SCHEME}{key}"));
            node.alt = Some(image.alt.clone().into());
            out.push(InlineNode::image(node));
        }
        start = index + OBJECT.len_utf8();
    }
    if start < text.len() || out.children().is_empty() {
        out.push(segment(content, start..text.len()));
    }
    out.with_leaf_key(para.key)
}

fn segment(content: &Inline, range: Range<usize>) -> InlineNode {
    let text = content.text()[range.clone()].to_owned();
    let marks = content
        .runs()
        .filter_map(|(run, marks)| {
            let from = run.start.max(range.start);
            let to = run.end.min(range.end);
            (from < to).then(|| (from - range.start..to - range.start, mark(marks)))
        })
        .collect();
    InlineNode::new(text).marks(marks)
}

fn mark(marks: &Marks) -> TextMark {
    TextMark {
        bold: marks.bold,
        italic: marks.italic,
        underline: marks.underline,
        link: marks.link.as_ref().map(|url| LinkMark {
            url: url.to_string().into(),
            ..LinkMark::default()
        }),
        ..TextMark::default()
    }
}
