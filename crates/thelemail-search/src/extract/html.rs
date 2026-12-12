use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::text::{is_space, trim};

const SKIPPED: &[&str] = &[
    "script", "style", "head", "template", "noscript", "svg", "math", "object", "embed", "iframe",
    "frame", "frameset", "title", "xml",
];
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];
const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "tbody",
    "tfoot",
    "thead",
    "tr",
    "ul",
];
const NAMED: &[(&str, &str)] = &[
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", "\u{a0}"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("hellip", "…"),
    ("mdash", "—"),
    ("ndash", "–"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("euro", "€"),
    ("pound", "£"),
    ("yen", "¥"),
    ("cent", "¢"),
    ("sect", "§"),
    ("deg", "°"),
    ("middot", "·"),
    ("bull", "•"),
    ("shy", ""),
    ("zwnj", "\u{200c}"),
    ("zwj", "\u{200d}"),
    ("times", "×"),
    ("divide", "÷"),
];
const MAX_DEPTH: usize = 256;

static ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)&(#x[0-9a-f]+|#[0-9]+|[a-z][a-z0-9]*);?").unwrap());
static HIDDEN_STYLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|;)[\s\u{feff}]*(?:display[\s\u{feff}]*:[\s\u{feff}]*none|visibility[\s\u{feff}]*:[\s\u{feff}]*hidden|mso-hide[\s\u{feff}]*:[\s\u{feff}]*all)",
    )
    .unwrap()
});
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(https?:|mailto:)").unwrap());
static MAILTO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^mailto:").unwrap());
static NAMED_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| NAMED.iter().copied().collect());

fn numeric(body: &str) -> String {
    let code = if body[1..].starts_with(['x', 'X']) {
        u32::from_str_radix(&body[2..], 16).ok()
    } else {
        body[1..].parse::<u32>().ok()
    };
    match code
        .and_then(|c| (c > 0).then_some(c))
        .and_then(char::from_u32)
    {
        Some(c) => c.to_string(),
        None => "\u{fffd}".to_owned(),
    }
}

pub fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    ENTITY
        .replace_all(text, |caps: &regex::Captures| {
            let body = &caps[1];
            if body.starts_with('#') {
                return numeric(body);
            }
            match NAMED_MAP.get(body.to_lowercase().as_str()) {
                Some(named) => (*named).to_owned(),
                None => caps[0].to_owned(),
            }
        })
        .into_owned()
}

fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if is_space(c) {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

struct Tag {
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: Vec<(String, String)>,
    end: usize,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn has(&self, name: &str) -> bool {
        self.attrs.iter().any(|(k, _)| k == name)
    }

    fn void(&self) -> bool {
        VOID.contains(&self.name.as_str())
    }
}

fn char_at(html: &str, i: usize) -> Option<char> {
    html.get(i..).and_then(|rest| rest.chars().next())
}

fn advance(html: &str, i: usize) -> usize {
    i + char_at(html, i).map_or(1, char::len_utf8)
}

fn skip_space(html: &str, mut i: usize) -> usize {
    while let Some(c) = char_at(html, i) {
        if !is_space(c) {
            break;
        }
        i += c.len_utf8();
    }
    i
}

fn read_tag(html: &str, start: usize) -> Option<Tag> {
    let bytes = html.as_bytes();
    let mut i = start + 1;
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let limit = start + 64;
    while i < limit
        && bytes
            .get(i)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b':' || *b == b'-')
    {
        i += 1;
    }
    let name = html[name_start..i].to_ascii_lowercase();
    let n = html.len();
    let mut attrs: Vec<(String, String)> = Vec::new();
    while i < n {
        i = skip_space(html, i);
        if i >= n {
            break;
        }
        if bytes[i] == b'>' {
            return Some(Tag {
                name,
                closing,
                self_closing: false,
                attrs,
                end: i + 1,
            });
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>') {
            return Some(Tag {
                name,
                closing,
                self_closing: true,
                attrs,
                end: i + 2,
            });
        }
        let attr_start = i;
        while let Some(c) = char_at(html, i) {
            if is_space(c) || c == '=' || c == '>' || c == '/' {
                break;
            }
            i += c.len_utf8();
        }
        let attr = html[attr_start..i].to_lowercase();
        if i == attr_start {
            i = advance(html, i);
            continue;
        }
        i = skip_space(html, i);
        let mut value = "";
        if bytes.get(i) == Some(&b'=') {
            i = skip_space(html, i + 1);
            match bytes.get(i) {
                Some(&q) if q == b'"' || q == b'\'' => {
                    let stop = html[i + 1..]
                        .find(q as char)
                        .map_or(n, |close| i + 1 + close);
                    value = &html[i + 1..stop];
                    i = stop + 1;
                }
                _ => {
                    let value_start = i;
                    while let Some(c) = char_at(html, i) {
                        if is_space(c) || c == '>' {
                            break;
                        }
                        i += c.len_utf8();
                    }
                    value = &html[value_start..i];
                }
            }
        }
        if !attrs.iter().any(|(k, _)| *k == attr) {
            attrs.push((attr, decode_entities(value)));
        }
    }
    None
}

fn hidden(tag: &Tag) -> bool {
    tag.has("hidden") || tag.attr("style").is_some_and(|s| HIDDEN_STYLE.is_match(s))
}

fn link_target(href: Option<&str>) -> Option<String> {
    let trimmed = trim(href?);
    LINK.is_match(trimmed).then(|| trimmed.to_owned())
}

fn tidy(text: &str) -> String {
    let mut spaced = String::with_capacity(text.len());
    let mut run = false;
    for c in text.chars() {
        if matches!(c, ' ' | '\t' | '\u{0c}' | '\u{0b}' | '\u{a0}') {
            if !run {
                spaced.push(' ');
            }
            run = true;
        } else {
            spaced.push(c);
            run = false;
        }
    }
    let lines: Vec<&str> = spaced.split('\n').collect();
    let mut joined = String::with_capacity(spaced.len());
    for (index, line) in lines.iter().enumerate() {
        let mut line = *line;
        if index > 0 {
            line = line.trim_start_matches(' ');
        }
        if index + 1 < lines.len() {
            line = line.trim_end_matches(' ');
        }
        if index > 0 {
            joined.push('\n');
        }
        joined.push_str(line);
    }
    let mut out = String::with_capacity(joined.len());
    let mut newlines = 0;
    for c in joined.chars() {
        if c == '\n' {
            newlines += 1;
            continue;
        }
        if newlines > 0 {
            out.push_str(if newlines >= 3 {
                "\n\n"
            } else {
                &"\n\n"[..newlines]
            });
            newlines = 0;
        }
        out.push(c);
    }
    if newlines > 0 {
        out.push_str(if newlines >= 3 {
            "\n\n"
        } else {
            &"\n\n"[..newlines]
        });
    }
    trim(&out).to_owned()
}

struct Anchor {
    href: Option<String>,
    start: usize,
}

pub fn html_to_text(html: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut skip: Vec<String> = Vec::new();
    let mut anchors: Vec<Anchor> = Vec::new();
    let n = html.len();
    let mut i = 0;
    while i < n {
        let lt = html[i..].find('<').map(|p| i + p);
        let text_end = lt.unwrap_or(n);
        if text_end > i && skip.is_empty() {
            out.push(collapse(&decode_entities(&html[i..text_end])));
        }
        let Some(lt) = lt else { break };
        if html[lt..].starts_with("<!--") {
            i = html[lt + 4..].find("-->").map_or(n, |c| lt + 4 + c + 3);
            continue;
        }
        if matches!(html.as_bytes().get(lt + 1), Some(b'!' | b'?')) {
            i = html[lt..].find('>').map_or(n, |c| lt + c + 1);
            continue;
        }
        let Some(tag) = read_tag(html, lt) else {
            if skip.is_empty() {
                out.push("<".to_owned());
            }
            i = lt + 1;
            continue;
        };
        i = tag.end;
        if let Some(top) = skip.last() {
            if tag.closing && tag.name == *top {
                skip.pop();
            } else if !tag.closing
                && !tag.self_closing
                && !tag.void()
                && tag.name == *top
                && skip.len() < MAX_DEPTH
            {
                skip.push(tag.name);
            }
            continue;
        }
        if !tag.closing
            && !tag.self_closing
            && !tag.void()
            && (SKIPPED.contains(&tag.name.as_str()) || hidden(&tag))
        {
            skip.push(tag.name);
            continue;
        }
        if tag.name == "a" {
            if !tag.closing {
                anchors.push(Anchor {
                    href: link_target(tag.attr("href")),
                    start: out.len(),
                });
            } else if let Some(anchor) = anchors.pop()
                && let Some(href) = anchor.href
            {
                let visible = out[anchor.start.min(out.len())..].concat();
                let visible = trim(&visible);
                let bare = MAILTO.replace(&href, "");
                if visible != href && visible != bare {
                    out.push(format!(" {href} "));
                }
            }
            continue;
        }
        if tag.name == "img" && !tag.closing {
            if let Some(alt) = tag.attr("alt").filter(|a| !a.is_empty()) {
                out.push(format!(" {alt} "));
            }
            continue;
        }
        if BLOCK.contains(&tag.name.as_str()) {
            out.push("\n".to_owned());
        } else if tag.name == "td" || tag.name == "th" {
            out.push(" ".to_owned());
        }
    }
    tidy(&out.concat())
}
