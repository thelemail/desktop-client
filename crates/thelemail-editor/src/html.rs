use std::sync::Arc;

use thelemail_render::{InlineParts, SanitizeOptions, sanitize_fragment, sanitize_signature_html};

use crate::clipboard::{
    INLINE_IMAGE_ATTR, Mode, SIGNATURE_ATTR, SIGNATURE_IMAGE_ATTR, map_fragment,
};
use crate::model::{BREAK, Image, Inline, Kind, Node, OBJECT};
use crate::uri::is_allowed_uri;

#[derive(Clone, PartialEq, Eq)]
enum Mark {
    Link(Arc<str>),
    Bold,
    Italic,
    Underline,
}

impl Mark {
    fn open(&self, out: &mut String) {
        match self {
            Mark::Link(href) => {
                out.push_str("<a target=\"_blank\" rel=\"noopener noreferrer nofollow\" href=\"");
                if is_allowed_uri(href) {
                    escape(href, true, out);
                }
                out.push_str("\">");
            }
            Mark::Bold => out.push_str("<strong>"),
            Mark::Italic => out.push_str("<em>"),
            Mark::Underline => out.push_str("<u>"),
        }
    }

    fn close(&self, out: &mut String) {
        out.push_str(match self {
            Mark::Link(_) => "</a>",
            Mark::Bold => "</strong>",
            Mark::Italic => "</em>",
            Mark::Underline => "</u>",
        });
    }
}

pub fn to_html(nodes: &[Node]) -> String {
    let mut out = String::new();
    write_nodes(nodes, &mut out);
    out
}

fn write_nodes(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Para(para) => {
                out.push_str("<p>");
                write_inline(&para.content, out);
                out.push_str("</p>");
            }
            Node::Container(container) => {
                let close = match container.kind {
                    Kind::BulletList => {
                        out.push_str("<ul>");
                        "</ul>"
                    }
                    Kind::OrderedList { start: 1 } => {
                        out.push_str("<ol>");
                        "</ol>"
                    }
                    Kind::OrderedList { start } => {
                        out.push_str(&format!("<ol start=\"{start}\">"));
                        "</ol>"
                    }
                    Kind::Item => {
                        out.push_str("<li>");
                        "</li>"
                    }
                    Kind::Quote => {
                        out.push_str("<blockquote class=\"eb-quote\">");
                        "</blockquote>"
                    }
                    Kind::Signature => {
                        out.push_str(&format!("<div {SIGNATURE_ATTR}=\"1\">"));
                        "</div>"
                    }
                };
                write_nodes(&container.children, out);
                out.push_str(close);
            }
        }
    }
}

fn write_inline(content: &Inline, out: &mut String) {
    let text = content.text();
    let mut images = content.images().iter();
    let mut active: Vec<Mark> = Vec::new();
    for (range, marks) in content.runs() {
        let mut wanted = Vec::new();
        if let Some(link) = &marks.link {
            wanted.push(Mark::Link(link.clone()));
        }
        if marks.bold {
            wanted.push(Mark::Bold);
        }
        if marks.italic {
            wanted.push(Mark::Italic);
        }
        if marks.underline {
            wanted.push(Mark::Underline);
        }
        let keep = active
            .iter()
            .zip(&wanted)
            .take_while(|(a, b)| a == b)
            .count();
        while active.len() > keep {
            active.pop().expect("active mark").close(out);
        }
        for mark in &wanted[keep..] {
            mark.open(out);
            active.push(mark.clone());
        }
        let mut plain = String::new();
        for c in text[range].chars() {
            match c {
                BREAK => {
                    escape(&plain, false, out);
                    plain.clear();
                    out.push_str("<br>");
                }
                OBJECT => {
                    escape(&plain, false, out);
                    plain.clear();
                    if let Some(image) = images.next() {
                        write_image(image, out);
                    }
                }
                c => plain.push(c),
            }
        }
        escape(&plain, false, out);
    }
    while let Some(mark) = active.pop() {
        mark.close(out);
    }
}

fn write_image(image: &Image, out: &mut String) {
    if let Some(cid) = &image.content_id {
        out.push_str("<img ");
        out.push_str(INLINE_IMAGE_ATTR);
        out.push_str("=\"");
        escape(cid, true, out);
        out.push_str("\" alt=\"");
        escape(&image.alt, true, out);
        out.push('"');
        if let Some(width) = image.width.as_deref().filter(|w| !w.is_empty()) {
            out.push_str(" width=\"");
            escape(width, true, out);
            out.push('"');
        }
        out.push_str(" src=\"cid:");
        escape(cid, true, out);
        out.push_str("\">");
        return;
    }
    out.push_str("<img");
    if !image.object_key.is_empty() {
        out.push(' ');
        out.push_str(SIGNATURE_IMAGE_ATTR);
        out.push_str("=\"");
        escape(&image.object_key, true, out);
        out.push('"');
    }
    out.push_str(" alt=\"");
    escape(&image.alt, true, out);
    out.push('"');
    if let Some(width) = image.width.as_deref().filter(|w| !w.is_empty()) {
        out.push_str(" width=\"");
        escape(width, true, out);
        out.push('"');
    }
    out.push_str(" src=\"\" class=\"sig-img\">");
}

fn escape(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attribute => out.push_str("&quot;"),
            '<' if !attribute => out.push_str("&lt;"),
            '>' if !attribute => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
}

pub fn to_text(nodes: &[Node]) -> String {
    let mut out = String::new();
    let mut first = true;
    write_text(nodes, &mut first, &mut out);
    out
}

fn write_text(nodes: &[Node], first: &mut bool, out: &mut String) {
    for node in nodes {
        if !std::mem::take(first) {
            out.push_str("\n\n");
        }
        match node {
            Node::Para(para) => out.extend(para.content.text().chars().filter(|&c| c != OBJECT)),
            Node::Container(container) => write_text(&container.children, first, out),
        }
    }
}

pub fn parse_html(raw: &str) -> Vec<Node> {
    let parts = InlineParts::new();
    let fragment = sanitize_fragment(
        raw,
        &SanitizeOptions {
            inline: &parts,
            strip_tracking: false,
        },
    );
    map_fragment(&fragment, Mode::Document)
}

pub fn parse_signature(raw: &str) -> Vec<Node> {
    parse_html(&sanitize_signature_html(raw, true))
}

pub fn has_content(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Para(para) => {
            !para.content.images().is_empty()
                || para
                    .content
                    .text()
                    .chars()
                    .any(|c| c != OBJECT && !c.is_whitespace())
        }
        Node::Container(container) => has_content(&container.children),
    })
}
