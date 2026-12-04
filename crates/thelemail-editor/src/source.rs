use std::sync::LazyLock;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;
use thelemail_render::sanitize_signature_html;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Html,
    Markdown,
    Plain,
}

static HTML_HINT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)</?(?:p|div|br|span|a|img|table|tr|td|ul|ol|li|strong|em|b|i|u|h[1-6])\b[^>]*>",
    )
    .unwrap()
});

static MD_HINT: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?m)^\s{0,3}#{1,6}\s+\S",
        r"\[[^\]]+\]\([^)]+\)",
        r"!\[[^\]]*\]\([^)]+\)",
        r"(?m)^\s{0,3}[-*+]\s+\S",
        r"(?m)^\s{0,3}\d+\.\s+\S",
        r"\*\*[^*\s][^*]*\*\*",
        r"(?m)^\s{0,3}>\s+\S",
        r"(?m)^\s{0,3}```",
        r"(?m)^\s{0,3}\|.+\|\s*$",
    ]
    .iter()
    .map(|re| Regex::new(re).unwrap())
    .collect()
});

pub fn detect_source_kind(text: &str) -> SourceKind {
    let t = js_trim(text);
    if t.is_empty() {
        return SourceKind::Plain;
    }
    if HTML_HINT.is_match(t) {
        return SourceKind::Html;
    }
    if MD_HINT.iter().any(|re| re.is_match(t)) {
        return SourceKind::Markdown;
    }
    SourceKind::Plain
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn escape_plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

static PARAGRAPH_GAP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{2,}").unwrap());

pub fn plain_to_html(text: &str) -> String {
    PARAGRAPH_GAP
        .split(text)
        .filter(|p| !js_trim(p).is_empty())
        .map(|p| format!("<p>{}</p>", escape_plain(js_trim(p)).replace('\n', "<br>")))
        .collect()
}

pub fn render_source(kind: SourceKind, source: &str) -> String {
    if js_trim(source).is_empty() {
        return String::new();
    }
    let raw = match kind {
        SourceKind::Markdown => markdown_to_html(source),
        SourceKind::Html => source.to_owned(),
        SourceKind::Plain => plain_to_html(source),
    };
    sanitize_signature_html(&raw, true)
}

pub fn markdown_to_html(source: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    let parser = Parser::new_ext(source, options).into_offset_iter();
    let mut writer = Writer::new(source);
    for (event, range) in parser {
        writer.event(event, range);
    }
    writer.finish()
}

struct Piece {
    plain: String,
    raw: Option<String>,
}

struct ListState {
    tight: bool,
}

struct Writer<'a> {
    source: &'a str,
    out: String,
    pieces: Vec<Piece>,
    lists: Vec<ListState>,
    link_depth: usize,
    image: Option<ImageState>,
    table_alignments: Vec<Alignment>,
    table_cell: usize,
    in_table_head: bool,
    table_body_open: bool,
    in_code_block: bool,
    html_block: Option<String>,
    paragraph_end: usize,
    item_has_block: Vec<bool>,
}

struct ImageState {
    dest: String,
    title: String,
    alt: String,
    depth: usize,
}

impl<'a> Writer<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            out: String::new(),
            pieces: Vec::new(),
            lists: Vec::new(),
            link_depth: 0,
            image: None,
            table_alignments: Vec::new(),
            table_cell: 0,
            in_table_head: false,
            table_body_open: false,
            in_code_block: false,
            html_block: None,
            paragraph_end: 0,
            item_has_block: Vec::new(),
        }
    }

    fn tight(&self) -> bool {
        self.lists.last().is_some_and(|l| l.tight)
    }

    fn push(&mut self, html: &str) {
        self.flush_text();
        self.out.push_str(html);
    }

    fn flush_text(&mut self) {
        if self.pieces.is_empty() {
            return;
        }
        let pieces = std::mem::take(&mut self.pieces);
        if self.link_depth > 0 {
            for piece in &pieces {
                match &piece.raw {
                    Some(raw) => self.out.push_str(raw),
                    None => self.out.push_str(&escape_text(&piece.plain)),
                }
            }
            return;
        }
        let plain: String = pieces.iter().map(|p| p.plain.as_str()).collect();
        let links = find_autolinks(&plain);
        let mut offset = 0;
        let mut link_iter = links.iter().peekable();
        let mut open_link: Option<&AutoLink> = None;
        for piece in &pieces {
            let start = offset;
            let end = offset + piece.plain.len();
            offset = end;
            let touches = links.iter().any(|l| l.start < end && l.end > start);
            if !touches {
                match &piece.raw {
                    Some(raw) => self.out.push_str(raw),
                    None => self.out.push_str(&escape_text(&piece.plain)),
                }
                continue;
            }
            let mut cursor = start;
            while cursor < end {
                if let Some(link) = open_link {
                    let stop = link.end.min(end);
                    self.out.push_str(&escape_text(&plain[cursor..stop]));
                    cursor = stop;
                    if stop == link.end {
                        self.out.push_str("</a>");
                        open_link = None;
                    }
                    continue;
                }
                match link_iter.peek() {
                    Some(link) if link.start < end => {
                        let link: &AutoLink = link_iter.next().unwrap();
                        if link.start > cursor {
                            self.out.push_str(&escape_text(&plain[cursor..link.start]));
                        }
                        self.out.push_str("<a href=\"");
                        self.out.push_str(&escape_text(&link.href));
                        self.out.push_str("\">");
                        cursor = link.start;
                        open_link = Some(link);
                    }
                    _ => {
                        self.out.push_str(&escape_text(&plain[cursor..end]));
                        cursor = end;
                    }
                }
            }
        }
        if open_link.is_some() {
            self.out.push_str("</a>");
        }
    }

    fn text(&mut self, text: &str, range: std::ops::Range<usize>) {
        if let Some(image) = self.image.as_mut() {
            image.alt.push_str(text);
            return;
        }
        let raw_slice = self.source.get(range.clone()).unwrap_or("");
        let raw = (raw_slice.len() > 2
            && raw_slice.starts_with('&')
            && raw_slice.ends_with(';')
            && raw_slice != text)
            .then(|| raw_slice.to_owned());
        self.pieces.push(Piece {
            plain: text.to_owned(),
            raw,
        });
        self.paragraph_end = range.end;
    }

    fn event(&mut self, event: Event<'_>, range: std::ops::Range<usize>) {
        if let Some(block) = self.html_block.as_mut() {
            match event {
                Event::Html(html) => {
                    block.push_str(&html);
                    return;
                }
                Event::End(TagEnd::HtmlBlock) => {
                    let block = self.html_block.take().unwrap();
                    self.push(block.trim_end_matches('\n'));
                    return;
                }
                _ => {}
            }
        }
        if self.in_code_block {
            match event {
                Event::Text(text) => {
                    self.out.push_str(&escape_text(&text));
                    return;
                }
                Event::End(TagEnd::CodeBlock) => {
                    self.in_code_block = false;
                    if !self.out.ends_with('\n') {
                        self.out.push('\n');
                    }
                    self.out.push_str("</code></pre>\n");
                    return;
                }
                _ => {}
            }
        }
        if self.image.is_some() {
            match event {
                Event::End(TagEnd::Image) => {
                    let image = self.image.as_mut().unwrap();
                    if image.depth > 0 {
                        image.depth -= 1;
                        return;
                    }
                    let image = self.image.take().unwrap();
                    let mut html = format!(
                        "<img src=\"{}\" alt=\"{}\"",
                        escape_text(&clean_url(&image.dest)),
                        escape_text(&image.alt)
                    );
                    if !image.title.is_empty() {
                        html.push_str(&format!(" title=\"{}\"", escape_text(&image.title)));
                    }
                    html.push('>');
                    self.push(&html);
                }
                Event::Start(Tag::Image { .. }) => {
                    self.image.as_mut().unwrap().depth += 1;
                }
                Event::Text(t) | Event::Code(t) => self.text(&t, range),
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => self.text(&text, range),
            Event::Code(code) => {
                let html = format!("<code>{}</code>", escape_text(&code));
                self.push(&html);
                self.paragraph_end = range.end;
            }
            Event::InlineHtml(html) | Event::Html(html) => {
                self.push(&html);
                self.paragraph_end = range.end;
            }
            Event::SoftBreak | Event::HardBreak => {
                self.push("<br>");
            }
            Event::Rule => self.push("<hr>\n"),
            Event::TaskListMarker(checked) => {
                self.push(if checked {
                    "<input checked=\"\" disabled=\"\" type=\"checkbox\"> "
                } else {
                    "<input disabled=\"\" type=\"checkbox\"> "
                });
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>, range: std::ops::Range<usize>) {
        if let Some(has_block) = self.item_has_block.last_mut()
            && !matches!(
                tag,
                Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. }
            )
        {
            *has_block = true;
        }
        match tag {
            Tag::Paragraph => {
                if !self.tight() || self.item_has_block.is_empty() {
                    self.push("<p>");
                }
                self.paragraph_end = range.start;
            }
            Tag::Heading { level, .. } => {
                let html = format!("<h{}>", level as usize);
                self.push(&html);
            }
            Tag::BlockQuote(_) => self.push("<blockquote>\n"),
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let html = if lang.is_empty() {
                    "<pre><code>".to_owned()
                } else {
                    format!("<pre><code class=\"language-{}\">", escape_text(&lang))
                };
                self.push(&html);
                self.in_code_block = true;
            }
            Tag::HtmlBlock => {
                self.flush_text();
                self.html_block = Some(String::new());
            }
            Tag::List(start) => {
                let tight = list_is_tight(self.source, range);
                self.lists.push(ListState { tight });
                let html = match start {
                    Some(1) => "<ol>\n".to_owned(),
                    Some(n) => format!("<ol start=\"{n}\">\n"),
                    None => "<ul>\n".to_owned(),
                };
                self.push(&html);
            }
            Tag::Item => {
                self.push("<li>");
                self.item_has_block.push(false);
            }
            Tag::Table(alignments) => {
                self.table_alignments = alignments;
                self.table_body_open = false;
                self.push("<table>\n");
            }
            Tag::TableHead => {
                self.in_table_head = true;
                self.table_cell = 0;
                self.push("<thead>\n<tr>\n");
            }
            Tag::TableRow => {
                self.table_cell = 0;
                if !self.table_body_open {
                    self.table_body_open = true;
                    self.push("<tbody>");
                }
                self.push("<tr>\n");
            }
            Tag::TableCell => {
                let tag = if self.in_table_head { "th" } else { "td" };
                let align = match self.table_alignments.get(self.table_cell) {
                    Some(Alignment::Left) => " align=\"left\"",
                    Some(Alignment::Center) => " align=\"center\"",
                    Some(Alignment::Right) => " align=\"right\"",
                    _ => "",
                };
                let html = format!("<{tag}{align}>");
                self.push(&html);
            }
            Tag::Emphasis => self.push("<em>"),
            Tag::Strong => self.push("<strong>"),
            Tag::Strikethrough => self.push("<del>"),
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                let href = match link_type {
                    LinkType::Email => format!("mailto:{dest_url}"),
                    _ => dest_url.to_string(),
                };
                let mut html = format!("<a href=\"{}\"", escape_text(&clean_url(&href)));
                if !title.is_empty() {
                    html.push_str(&format!(" title=\"{}\"", escape_text(&title)));
                }
                html.push('>');
                self.push(&html);
                self.link_depth += 1;
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.flush_text();
                self.image = Some(ImageState {
                    dest: dest_url.to_string(),
                    title: title.to_string(),
                    alt: String::new(),
                    depth: 0,
                });
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.flush_text();
                let trailing: String = self.source[self.paragraph_end.min(self.source.len())..]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                let at_line_end = self.source[self.paragraph_end.min(self.source.len())..]
                    .trim_start_matches([' ', '\t'])
                    .chars()
                    .next()
                    .is_none_or(|c| c == '\n' || c == '\r');
                if at_line_end && !trailing.is_empty() && self.lists.is_empty() {
                    self.out.push_str(&trailing);
                }
                if !self.tight() || self.item_has_block.is_empty() {
                    self.out.push_str("</p>\n");
                }
            }
            TagEnd::Heading(level) => {
                let html = format!("</h{}>\n", level as usize);
                self.push(&html);
            }
            TagEnd::BlockQuote(_) => self.push("</blockquote>\n"),
            TagEnd::List(ordered) => {
                self.lists.pop();
                self.push(if ordered { "</ol>\n" } else { "</ul>\n" });
            }
            TagEnd::Item => {
                self.item_has_block.pop();
                self.push("</li>\n");
            }
            TagEnd::Table => {
                if self.table_body_open {
                    self.push("</tbody>");
                }
                self.push("</table>\n");
            }
            TagEnd::TableHead => {
                self.in_table_head = false;
                self.push("</tr>\n</thead>\n");
            }
            TagEnd::TableRow => self.push("</tr>\n"),
            TagEnd::TableCell => {
                let tag = if self.in_table_head { "th" } else { "td" };
                let html = format!("</{tag}>\n");
                self.push(&html);
                self.table_cell += 1;
            }
            TagEnd::Emphasis => self.push("</em>"),
            TagEnd::Strong => self.push("</strong>"),
            TagEnd::Strikethrough => self.push("</del>"),
            TagEnd::Link => {
                self.push("</a>");
                self.link_depth = self.link_depth.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn finish(mut self) -> String {
        self.flush_text();
        if let Some(block) = self.html_block.take() {
            self.out.push_str(block.trim_end_matches('\n'));
        }
        self.out
    }
}

fn list_is_tight(source: &str, range: std::ops::Range<usize>) -> bool {
    let body = source.get(range).unwrap_or("");
    let body = body.trim_end_matches(['\n', '\r', ' ', '\t']);
    let lines = body.lines();
    let mut previous_blank = false;
    let mut fenced = false;
    for line in lines {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        }
        if fenced {
            continue;
        }
        if line.trim().is_empty() {
            previous_blank = true;
            continue;
        }
        if previous_blank {
            return false;
        }
    }
    true
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn clean_url(href: &str) -> String {
    let mut out = String::with_capacity(href.len());
    for c in href.chars() {
        let keep = c.is_ascii_alphanumeric() || ";,/?:@&=+$-_.!~*'()#%".contains(c);
        if keep {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

struct AutoLink {
    start: usize,
    end: usize,
    href: String,
}

static URL_START: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:https?://|ftp://|www\.)").unwrap());

static URL_BODY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?i:(?:ftp|https?)://|www\.)(?:[a-zA-Z0-9\-]+\.?)+[^\s<]*").unwrap()
});

static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9._+-]+@[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]*[a-zA-Z0-9])+").unwrap()
});

fn is_email_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || ".!#$%&'*+/=?_`{|}~-".contains(c)
}

fn backpedal(url: &str) -> &str {
    let mut end = url.len();
    loop {
        let slice = &url[..end];
        let Some(last) = slice.chars().last() else {
            break;
        };
        if "?!.,:;*_'\"~".contains(last) {
            end -= last.len_utf8();
            continue;
        }
        if last == ')' {
            let opens = slice.matches('(').count();
            let closes = slice.matches(')').count();
            if closes > opens {
                end -= 1;
                continue;
            }
        }
        if last == ';'
            && let Some(amp) = slice.rfind('&')
            && slice[amp + 1..end - 1]
                .chars()
                .all(|c| c.is_ascii_alphanumeric())
        {
            end = amp;
            continue;
        }
        break;
    }
    &url[..end]
}

fn find_autolinks(text: &str) -> Vec<AutoLink> {
    let mut links: Vec<AutoLink> = Vec::new();
    for m in URL_START.find_iter(text) {
        if links.iter().any(|l| m.start() < l.end) {
            continue;
        }
        let Some(body) = URL_BODY.find(&text[m.start()..]) else {
            continue;
        };
        let url = backpedal(body.as_str());
        if url.len() <= m.as_str().len() {
            continue;
        }
        let href = if m.as_str().eq_ignore_ascii_case("www.") {
            format!("http://{url}")
        } else {
            url.to_owned()
        };
        links.push(AutoLink {
            start: m.start(),
            end: m.start() + url.len(),
            href,
        });
    }
    for m in EMAIL.find_iter(text) {
        if links.iter().any(|l| m.start() < l.end && m.end() > l.start) {
            continue;
        }
        let before = text[..m.start()].chars().last();
        if before.is_some_and(is_email_char) {
            continue;
        }
        let after = text[m.end()..].chars().next();
        if after.is_some_and(|c| c == '-' || c == '_') {
            continue;
        }
        let email = backpedal(m.as_str());
        links.push(AutoLink {
            start: m.start(),
            end: m.start() + email.len(),
            href: format!("mailto:{email}"),
        });
    }
    links.sort_by_key(|l| l.start);
    links
}

static TURNDOWN: LazyLock<htmd::HtmlToMarkdown> = LazyLock::new(|| {
    use htmd::options::{
        BulletListMarker, CodeBlockFence, CodeBlockStyle, HeadingStyle, HrStyle, Options,
    };
    htmd::HtmlToMarkdown::builder()
        .options(Options {
            heading_style: HeadingStyle::Atx,
            hr_style: HrStyle::Asterisks,
            code_block_style: CodeBlockStyle::Fenced,
            code_block_fence: CodeBlockFence::Backticks,
            bullet_list_marker: BulletListMarker::Dash,
            ul_bullet_spacing: 3,
            ol_number_spacing: 2,
            ..Default::default()
        })
        .add_handler(
            vec!["img"],
            |handlers: &dyn htmd::element_handler::Handlers,
             element: &htmd::element_handler::Element| {
                let src = element
                    .node
                    .attr("src")
                    .map(|v| v.trim().to_owned())
                    .unwrap_or_default();
                if src.is_empty() {
                    Some("".into())
                } else {
                    handlers.fallback(element)
                }
            },
        )
        .build()
});

pub fn html_to_markdown(html: &str) -> String {
    TURNDOWN.convert(html).unwrap_or_default()
}
