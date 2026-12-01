use crate::dom::{DOCUMENT, Data, Dom, parse};

const HIDDEN: &[&str] = &["head", "style", "script", "template", "noscript", "title"];

const BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "caption",
    "dd",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "td",
    "th",
    "tr",
    "ul",
];

fn walk(dom: &Dom, id: usize, out: &mut String) {
    match &dom.nodes[id].data {
        Data::Text(text) => out.push_str(text),
        Data::Element { name, .. } => {
            let local = name.local.as_ref();
            if HIDDEN.contains(&local) {
                return;
            }
            let block = BLOCKS.contains(&local);
            if block && !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            for child in dom.children(id) {
                walk(dom, child, out);
            }
            if block && !out.ends_with('\n') {
                out.push('\n');
            }
        }
        _ => {
            for child in dom.children(id) {
                walk(dom, child, out);
            }
        }
    }
}

pub fn visible_text(src_doc: &str) -> String {
    let dom = parse(src_doc);
    let mut out = String::new();
    walk(&dom, DOCUMENT, &mut out);
    out
}

fn fold(text: &str) -> Vec<char> {
    text.chars().flat_map(char::to_lowercase).collect()
}

pub fn count_matches(haystack: &str, needle: &str) -> usize {
    let needle = fold(needle.trim());
    if needle.is_empty() {
        return 0;
    }
    let haystack = fold(haystack);
    let mut count = 0;
    let mut at = 0;
    while at + needle.len() <= haystack.len() {
        if haystack[at..at + needle.len()] == needle[..] {
            count += 1;
            at += needle.len();
        } else {
            at += 1;
        }
    }
    count
}

pub fn is_designed_doc(src_doc: &str) -> bool {
    let head = src_doc.get(..96).unwrap_or(src_doc);
    head.split_once('>')
        .and_then(|(_, rest)| rest.split_once('>'))
        .is_some_and(|(root, _)| root.starts_with("<html") && root.contains(r#"class="designed""#))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Theme, build_src_doc, with_theme};

    #[test]
    fn text_skips_head_and_style_and_breaks_blocks() {
        let doc = build_src_doc(
            "<p>Hello <b>Ada</b></p><style>p{}</style><div>Bye</div>",
            false,
        );
        assert_eq!(visible_text(&doc), "Hello Ada\nBye\n");
    }

    #[test]
    fn matches_are_case_insensitive_and_non_overlapping() {
        assert_eq!(count_matches("Aaaa CAFÉ café", "aa"), 2);
        assert_eq!(count_matches("Aaaa CAFÉ café", "café"), 2);
        assert_eq!(count_matches("abc", "  "), 0);
        assert_eq!(count_matches("ab", "abc"), 0);
    }

    #[test]
    fn designed_flag_reads_the_root_element() {
        let designed = build_src_doc(
            r##"<table bgcolor="#eee"><tr><td>x</td></tr></table>"##,
            false,
        );
        let plain = build_src_doc(r#"<p class="designed">x</p>"#, false);
        assert!(is_designed_doc(&designed));
        assert!(is_designed_doc(&with_theme(&designed, Theme::Dark)));
        assert!(!is_designed_doc(&plain));
        assert!(!is_designed_doc(""));
    }
}
