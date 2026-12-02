use crate::collections::rules::{is_js_space, js_trim};

pub use thelemail_render::stripped_subject;

const NO_SUBJECT: &str = "(no subject)";

fn prefixed(t: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|p| {
        t.len() > p.len()
            && t.is_char_boundary(p.len())
            && t[..p.len()].eq_ignore_ascii_case(p)
            && t[p.len()..].chars().next().is_some_and(is_js_space)
    })
}

fn with_prefix(s: &str, label: &str, prefixes: &[&str]) -> String {
    let t = js_trim(s);
    if prefixed(t, prefixes) {
        t.to_owned()
    } else {
        format!("{label}: {}", if t.is_empty() { NO_SUBJECT } else { t })
    }
}

pub fn reply_subject(s: &str) -> String {
    with_prefix(s, "Re", &["re:"])
}

pub fn forward_subject(s: &str) -> String {
    with_prefix(s, "Fwd", &["fwd:", "fw:"])
}
