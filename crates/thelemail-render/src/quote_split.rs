use std::collections::HashMap;
use std::sync::LazyLock;

use html5ever::ns;
use regex::Regex;

use crate::dom::{self, DOCUMENT, Data, Dom, NodeId};
use crate::js;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitKind {
    Quoted,
    Forwarded,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteSplit {
    pub kind: SplitKind,
    pub main: String,
    pub quoted: Option<String>,
}

impl QuoteSplit {
    fn whole(kind: SplitKind, main: &str) -> Self {
        Self {
            kind,
            main: main.to_owned(),
            quoted: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Candidate {
    Container,
    Blockquote,
    Header,
}

const CONTAINER_CLASSES: [&str; 4] = [
    "gmail_quote",
    "gmail_quote_container",
    "protonmail_quote",
    "yahoo_quoted",
];

const HEADER_ID_SUFFIXES: [&str; 2] = ["divRplyFwdMsg", "appendonsend"];

const HEADER_CLASS: &str = "OutlookMessageHeader";

const MEDIA_TAGS: [&str; 8] = [
    "img", "video", "audio", "svg", "canvas", "iframe", "object", "embed",
];

const SKIP_TAGS: [&str; 5] = ["style", "script", "template", "title", "head"];

const BLOCK_TAGS: [&str; 36] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "dd",
    "div",
    "dl",
    "dt",
    "fieldset",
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
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

const MAX_ATTRIBUTION_UNITS: usize = 400;

const MAX_ATTRIBUTION_BODY: usize = 300;

const HEADER_LOOKAHEAD: usize = 5;

static CASE_CLASSES: LazyLock<HashMap<char, Vec<char>>> = LazyLock::new(|| {
    let mut classes: HashMap<char, Vec<char>> = HashMap::new();
    for code in 0..=0xFFFFu32 {
        if let Some(c) = char::from_u32(code) {
            classes.entry(canonicalize(c)).or_default().push(c);
        }
    }
    classes
});

fn canonicalize(c: char) -> char {
    let mut upper = c.to_uppercase();
    let (Some(u), None) = (upper.next(), upper.next()) else {
        return c;
    };
    if u32::from(c) >= 128 && u32::from(u) < 128 {
        return c;
    }
    u
}

fn ci(literal: &str) -> String {
    let mut out = String::new();
    for c in literal.chars() {
        match CASE_CLASSES.get(&canonicalize(c)) {
            Some(class) if class.len() > 1 => {
                out.push('[');
                for member in class {
                    out.push_str(&regex::escape(&member.to_string()));
                }
                out.push(']');
            }
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
    }
    out
}

fn alt(literals: &[&str]) -> String {
    let parts: Vec<String> = literals.iter().map(|l| ci(l)).collect();
    format!("(?:{})", parts.join("|"))
}

fn ws() -> String {
    format!("[{}]", js::WHITESPACE_CLASS)
}

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"))
}

const FROM_WORDS: [&str; 4] = ["From", "Von", "De", "От"];

static ATTRIBUTION_LATIN: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^{}(?-u:\b)((?s:.)+)(?-u:\b){}{}*:$",
        alt(&["On", "Le", "Am", "El", "Em", "Den", "Op", "Il", "W dniu"]),
        alt(&[
            "wrote",
            "a écrit",
            "schrieb",
            "escribió",
            "escreveu",
            "skrev",
            "schreef",
            "ha scritto",
            "napisał(a)",
            "napisała",
            "napisał",
        ]),
        ws()
    ))
});

static ATTRIBUTION_CYRILLIC: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^((?s:.)+){ws}{}{ws}*:$",
        alt(&["пишет", "написал(а)", "написала", "написал"]),
        ws = ws()
    ))
});

static FORWARDED: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        "(?:^|[\n\r\u{2028}\u{2029}])[ \t>]*(?:-{{3,}}{ws}*{}|{}{ws}*:)",
        alt(&[
            "Forwarded message",
            "Message transféré",
            "Weitergeleitete Nachricht",
            "Mensaje reenviado",
            "Mensagem encaminhada",
            "Inoltrato",
            "Pesan diteruskan",
            "Пересылаемое сообщение",
            "Сообщение пересл",
        ]),
        ci("Begin forwarded message"),
        ws = ws()
    ))
});

static ORIGINAL_MESSAGE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        "^-{{2,}}{ws}*{}{ws}*-{{2,}}$",
        alt(&[
            "Original Message",
            "Ursprüngliche Nachricht",
            "Message d'origine",
            "Mensaje original",
            "Mensagem original",
            "Исходное сообщение",
        ]),
        ws = ws()
    ))
});

static HEADER_FROM: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^\*?{}{ws}*:\*?{ws}*[^{}]",
        alt(&FROM_WORDS),
        js::WHITESPACE_CLASS,
        ws = ws()
    ))
});

static HEADER_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^\*?{}{}*:",
        alt(&[
            "Sent",
            "Date",
            "Gesendet",
            "Datum",
            "Envoyé",
            "Enviado",
            "Enviada",
            "Отправлено",
            "Дата",
        ]),
        ws()
    ))
});

static HEADER_START: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^{ws}*(?:-|\*?{}{ws}*:)",
        alt(&FROM_WORDS),
        ws = ws()
    ))
});

static QUOTE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(&format!("^{}*>", ws())));

static SIGNATURE: LazyLock<Regex> = LazyLock::new(|| regex("^-- ?$"));

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

fn collapse(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_space = false;
    for c in s.chars() {
        if js::is_whitespace(c) {
            in_space = true;
        } else {
            if in_space && !out.is_empty() {
                out.push(' ');
            }
            in_space = false;
            out.push(c);
        }
    }
    out
}

fn body_fits(captures: Option<regex::Captures<'_>>) -> bool {
    captures
        .and_then(|c| c.get(1))
        .is_some_and(|m| (1..=MAX_ATTRIBUTION_BODY).contains(&utf16_len(m.as_str())))
}

fn is_attribution(s: &str) -> bool {
    let line = collapse(s);
    if line.is_empty() || utf16_len(&line) > MAX_ATTRIBUTION_UNITS {
        return false;
    }
    body_fits(ATTRIBUTION_LATIN.captures(&line)) || body_fits(ATTRIBUTION_CYRILLIC.captures(&line))
}

fn is_header_at<S: AsRef<str>>(lines: &[S], i: usize) -> bool {
    let line = js::trim(lines[i].as_ref());
    if ORIGINAL_MESSAGE.is_match(line) {
        return true;
    }
    if !HEADER_FROM.is_match(line) {
        return false;
    }
    let end = lines.len().min(i + HEADER_LOOKAHEAD);
    (i + 1..end).any(|j| HEADER_FIELD.is_match(js::trim(lines[j].as_ref())))
}

fn first_line(s: &str) -> &str {
    s.split('\n')
        .find(|l| !js::trim(l).is_empty())
        .unwrap_or("")
}

fn html_tag(dom: &Dom, id: NodeId) -> Option<&str> {
    dom.element_name(id)
        .filter(|name| name.ns == ns!(html))
        .map(|name| &*name.local)
}

fn is_skipped(dom: &Dom, id: NodeId) -> bool {
    html_tag(dom, id).is_some_and(|tag| SKIP_TAGS.contains(&tag))
}

fn is_media(dom: &Dom, id: NodeId) -> bool {
    dom.element_name(id)
        .is_some_and(|name| MEDIA_TAGS.contains(&&*name.local))
}

fn has_class(dom: &Dom, id: NodeId, wanted: &str) -> bool {
    dom.attr(id, "class").is_some_and(|value| {
        value
            .split(['\t', '\n', '\x0C', '\r', ' '])
            .filter(|token| !token.is_empty())
            .any(|token| {
                if dom.quirks {
                    token.eq_ignore_ascii_case(wanted)
                } else {
                    token == wanted
                }
            })
    })
}

enum Walk {
    Enter(NodeId),
    Leave,
}

struct TextOut {
    text: String,
    visible: usize,
    limit: Option<usize>,
}

impl TextOut {
    fn push(&mut self, s: &str) -> bool {
        if let Some(limit) = self.limit {
            self.visible += s
                .chars()
                .filter(|c| !js::is_whitespace(*c))
                .map(char::len_utf16)
                .sum::<usize>();
            if self.visible > limit {
                return false;
            }
        }
        self.text.push_str(s);
        true
    }
}

fn walk_text(dom: &Dom, node: NodeId, limit: Option<usize>) -> Option<String> {
    let mut out = TextOut {
        text: String::new(),
        visible: 0,
        limit,
    };
    let mut stack = vec![Walk::Enter(node)];
    while let Some(step) = stack.pop() {
        let id = match step {
            Walk::Leave => {
                out.push("\n");
                continue;
            }
            Walk::Enter(id) => id,
        };
        match &dom.nodes[id].data {
            Data::Text(text) => {
                if !out.push(text) {
                    return None;
                }
            }
            Data::Element { .. } | Data::Fragment => {
                if is_skipped(dom, id) {
                    continue;
                }
                let tag = html_tag(dom, id);
                if tag == Some("br") {
                    out.push("\n");
                    continue;
                }
                let block = tag.is_some_and(|t| BLOCK_TAGS.contains(&t));
                if block {
                    out.push("\n");
                    stack.push(Walk::Leave);
                }
                let mut children: Vec<NodeId> = dom.children(id).collect();
                children.reverse();
                stack.extend(children.into_iter().map(Walk::Enter));
            }
            _ => {}
        }
    }
    Some(out.text)
}

fn block_text(dom: &Dom, node: NodeId) -> String {
    walk_text(dom, node, None).unwrap_or_default()
}

fn content_flags(dom: &Dom, roots: &[NodeId]) -> Vec<bool> {
    let mut flags = vec![false; dom.nodes.len()];
    for &root in roots {
        let mut order = vec![root];
        order.extend(dom.descendants(root));
        for &id in order.iter().rev() {
            flags[id] = match &dom.nodes[id].data {
                Data::Text(text) => !js::trim(text).is_empty(),
                Data::Element { .. } => {
                    !is_skipped(dom, id)
                        && (is_media(dom, id) || dom.children(id).any(|child| flags[child]))
                }
                _ => false,
            };
        }
    }
    flags
}

fn has_content(dom: &Dom, node: NodeId) -> bool {
    content_flags(dom, &[node])[node]
}

struct Finder<'a> {
    dom: &'a Dom,
    body: NodeId,
    content: Vec<bool>,
    clear_after: Vec<bool>,
    prev_content: Vec<Option<NodeId>>,
    attributions: HashMap<NodeId, Option<NodeId>>,
}

impl<'a> Finder<'a> {
    fn new(dom: &'a Dom, body: NodeId) -> Self {
        let content = content_flags(dom, &[body]);
        let len = dom.nodes.len();
        let mut later_content = vec![false; len];
        let mut prev_content = vec![None; len];
        let mut parents = vec![body];
        parents.extend(dom.descendants(body));
        for &parent in &parents {
            let children: Vec<NodeId> = dom.children(parent).collect();
            let mut seen = false;
            for &child in children.iter().rev() {
                later_content[child] = seen;
                seen |= content[child];
            }
            let mut last = None;
            for &child in &children {
                prev_content[child] = last;
                if content[child] {
                    last = Some(child);
                }
            }
        }
        let mut clear_after = vec![false; len];
        for id in dom.descendants(body) {
            let parent_clear = match dom.parent(id) {
                Some(parent) if parent != body => clear_after[parent],
                _ => true,
            };
            clear_after[id] = parent_clear && !later_content[id];
        }
        Self {
            dom,
            body,
            content,
            clear_after,
            prev_content,
            attributions: HashMap::new(),
        }
    }

    fn with_content(&self, from: NodeId) -> Option<NodeId> {
        if self.content[from] {
            Some(from)
        } else {
            self.prev_content[from]
        }
    }

    fn limited_text(&self, node: NodeId) -> Option<String> {
        walk_text(self.dom, node, Some(MAX_ATTRIBUTION_UNITS))
    }

    fn find_attribution(&mut self, before: Option<NodeId>) -> Option<NodeId> {
        let mut visited = Vec::new();
        let mut before = before;
        let found = loop {
            let Some(p) = before.and_then(|b| self.with_content(b)) else {
                break None;
            };
            if let Some(known) = self.attributions.get(&p) {
                break *known;
            }
            visited.push(p);
            let text = self.limited_text(p);
            if text.as_deref().is_some_and(is_attribution) {
                break Some(p);
            }
            if let Some(q) = self.prev_content[p]
                && let (Some(head), Some(tail)) = (self.limited_text(q), text.as_deref())
                && is_attribution(&format!("{head} {tail}"))
            {
                break Some(q);
            }
            if !matches!(self.dom.nodes[p].data, Data::Element { .. }) {
                break None;
            }
            before = self.dom.last_child(p);
        };
        for p in visited {
            self.attributions.insert(p, found);
        }
        found
    }

    fn is_header_element(&self, id: NodeId) -> bool {
        if !matches!(html_tag(self.dom, id), Some("div" | "p")) {
            return false;
        }
        if !HEADER_START.is_match(&self.dom.text_content(id)) {
            return false;
        }
        let text = block_text(self.dom, id);
        let lines: Vec<&str> = text
            .split('\n')
            .filter(|l| !js::trim(l).is_empty())
            .collect();
        !lines.is_empty() && is_header_at(&lines, 0)
    }

    fn candidate(&self, id: NodeId) -> Option<Candidate> {
        let dom = self.dom;
        let local = dom.element_name(id).map(|n| &*n.local);
        let cite = local == Some("blockquote")
            && dom
                .attr(id, "type")
                .is_some_and(|t| t.eq_ignore_ascii_case("cite"));
        if cite || CONTAINER_CLASSES.iter().any(|c| has_class(dom, id, c)) {
            return Some(Candidate::Container);
        }
        let header_id = dom.attr(id, "id").is_some_and(|value| {
            HEADER_ID_SUFFIXES
                .iter()
                .any(|suffix| value.ends_with(suffix))
        });
        if header_id || has_class(dom, id, HEADER_CLASS) {
            return Some(Candidate::Header);
        }
        if html_tag(dom, id) == Some("blockquote") {
            return Some(Candidate::Blockquote);
        }
        if self.is_header_element(id) {
            return Some(Candidate::Header);
        }
        None
    }

    fn quote_start(&mut self) -> Option<NodeId> {
        let dom = self.dom;
        let body = self.body;
        let mut cursor = dom.first_child(body);
        while let Some(id) = cursor {
            let kind = match dom.nodes[id].data {
                Data::Element { .. } => self.candidate(id),
                _ => None,
            };
            let Some(kind) = kind else {
                cursor = dom.next_in_tree(id, body);
                continue;
            };
            if kind == Candidate::Header {
                return self.find_attribution(dom.prev_sibling(id)).or(Some(id));
            }
            if self.clear_after[id] {
                let attribution = self.find_attribution(dom.prev_sibling(id));
                if kind != Candidate::Blockquote || attribution.is_some() {
                    return attribution.or(Some(id));
                }
            }
            cursor = dom.following(id, body);
        }
        None
    }
}

fn extract_to_end(dom: &mut Dom, start: NodeId, body: NodeId) -> NodeId {
    let holder = dom.create_html_element("div");
    let mut chain = Vec::new();
    let mut cur = start;
    while let Some(parent) = dom.parent(cur) {
        if parent == body {
            break;
        }
        chain.push(parent);
        cur = parent;
    }
    chain.reverse();
    let mut target = holder;
    let mut pending: Vec<(NodeId, Option<NodeId>)> = Vec::new();
    for &ancestor in &chain {
        let clone = dom.shallow_clone(ancestor);
        dom.append_child(target, clone);
        pending.push((target, dom.next_sibling(ancestor)));
        target = clone;
    }
    let mut node = Some(start);
    while let Some(id) = node {
        node = dom.next_sibling(id);
        dom.append_child(target, id);
    }
    for (parent_target, mut after) in pending {
        while let Some(id) = after {
            after = dom.next_sibling(id);
            dom.append_child(parent_target, id);
        }
    }
    holder
}

fn trim_trailing(dom: &mut Dom, node: NodeId) {
    let mut node = node;
    while let Some(last) = dom.last_child(node) {
        if is_skipped(dom, last) {
            return;
        }
        if !has_content(dom, last) {
            dom.detach(last);
            continue;
        }
        if !matches!(dom.nodes[last].data, Data::Element { .. }) {
            return;
        }
        node = last;
    }
}

pub fn split_quoted_html(html: &str) -> QuoteSplit {
    let mut dom = dom::parse(html);
    let Some(body) = dom.first_element(DOCUMENT, "body") else {
        return QuoteSplit::whole(SplitKind::None, html);
    };

    let styles: Vec<NodeId> = dom
        .descendants(DOCUMENT)
        .into_iter()
        .filter(|&id| dom.element_name(id).is_some_and(|n| &*n.local == "style"))
        .collect();
    let style_html: String = styles.iter().map(|&id| dom.outer_html(id)).collect();
    for &id in &styles {
        dom.detach(id);
    }

    let start = Finder::new(&dom, body).quote_start();
    let Some(start) = start else {
        let kind = if FORWARDED.is_match(&block_text(&dom, body)) {
            SplitKind::Forwarded
        } else {
            SplitKind::None
        };
        return QuoteSplit::whole(kind, html);
    };

    let holder = extract_to_end(&mut dom, start, body);
    trim_trailing(&mut dom, body);

    if FORWARDED.is_match(&block_text(&dom, body))
        || FORWARDED.is_match(first_line(&block_text(&dom, holder)))
    {
        return QuoteSplit::whole(SplitKind::Forwarded, html);
    }
    if !has_content(&dom, body) {
        return QuoteSplit::whole(SplitKind::None, html);
    }

    QuoteSplit {
        kind: SplitKind::Quoted,
        main: format!("{style_html}{}", dom.inner_html(body)),
        quoted: Some(format!("{style_html}{}", dom.inner_html(holder))),
    }
}

fn trailing_quote_cut(lines: &[&str]) -> Option<usize> {
    let blank = |l: &str| js::trim(l).is_empty();
    let mut i = lines.iter().rposition(|l| !blank(l))?;
    if !QUOTE_LINE.is_match(lines[i]) {
        let sig = lines[..=i]
            .iter()
            .rposition(|l| SIGNATURE.is_match(l) || QUOTE_LINE.is_match(l))?;
        if !SIGNATURE.is_match(lines[sig]) {
            return None;
        }
        i = lines[..sig].iter().rposition(|l| !blank(l))?;
    }
    if !QUOTE_LINE.is_match(lines[i]) {
        return None;
    }

    let mut start = i;
    for k in (0..i).rev() {
        if QUOTE_LINE.is_match(lines[k]) {
            start = k;
        } else if !blank(lines[k]) {
            break;
        }
    }

    let a = lines[..start].iter().rposition(|l| !blank(l))?;
    if is_attribution(lines[a]) {
        return Some(a);
    }
    if a > 0 && is_attribution(&format!("{} {}", lines[a - 1], lines[a])) {
        return Some(a - 1);
    }
    None
}

fn text_cut(lines: &[&str]) -> Option<usize> {
    let header = (0..lines.len()).find(|&i| is_header_at(lines, i));
    match (trailing_quote_cut(lines), header) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

pub fn split_quoted_text(text: &str) -> QuoteSplit {
    let lines = split_lines(text);
    let Some(cut) = text_cut(&lines) else {
        let kind = if FORWARDED.is_match(text) {
            SplitKind::Forwarded
        } else {
            SplitKind::None
        };
        return QuoteSplit::whole(kind, text);
    };

    let main_joined = lines[..cut].join("\n");
    let main = main_joined.trim_end_matches(js::is_whitespace);
    let quoted = lines[cut..].join("\n");
    if FORWARDED.is_match(main) || FORWARDED.is_match(first_line(&quoted)) {
        return QuoteSplit::whole(SplitKind::Forwarded, text);
    }
    if js::trim(main).is_empty() {
        return QuoteSplit::whole(SplitKind::None, text);
    }

    QuoteSplit {
        kind: SplitKind::Quoted,
        main: main.to_owned(),
        quoted: Some(quoted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTAINER_ONLY: &str =
        r#"<p>Ok</p><div class="GMAIL_QUOTE"><div>On Tue, Bo wrote:</div><p>older</p></div>"#;

    #[test]
    fn quirks_documents_match_classes_without_case() {
        let split = split_quoted_html(CONTAINER_ONLY);
        assert_eq!(split.kind, SplitKind::Quoted);
        assert_eq!(split.main, "<p>Ok</p>");
    }

    #[test]
    fn standards_documents_match_classes_exactly() {
        let split = split_quoted_html(&format!("<!doctype html>{CONTAINER_ONLY}"));
        assert_eq!(split.kind, SplitKind::None);
    }

    #[test]
    fn partially_selected_ancestors_are_cloned_into_the_quote() {
        let split = split_quoted_html(
            r#"<div id="w" class="c"><section><p>Ok</p><div>On Tue, Bo wrote:</div><blockquote>x</blockquote></section><span></span></div>"#,
        );
        assert_eq!(split.kind, SplitKind::Quoted);
        assert_eq!(
            split.main,
            r#"<div id="w" class="c"><section><p>Ok</p></section></div>"#
        );
        assert_eq!(
            split.quoted.as_deref(),
            Some(
                r#"<div id="w" class="c"><section><div>On Tue, Bo wrote:</div><blockquote>x</blockquote></section><span></span></div>"#
            )
        );
    }

    #[test]
    fn case_folding_follows_ecmascript() {
        assert!(is_attribution("Am 3. Nov. Bo SCHRIEB:"));
        assert!(!is_attribution("Am 3. Nov. Bo ſchrieb:"));
        assert!(!is_attribution("Den tis Bo s\u{212A}rev:"));
        assert!(is_attribution("Den tis Bo SKREV:"));
        assert!(is_attribution("Bo ПИШЕТ:"));
    }

    #[test]
    fn attribution_length_counts_utf16_units() {
        let fits = format!("On {} wrote:", "\u{1F600}".repeat(149));
        let over = format!("On {} wrote:", "\u{1F600}".repeat(150));
        assert!(is_attribution(&fits));
        assert!(!is_attribution(&over));
    }
}
