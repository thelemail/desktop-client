use std::borrow::Cow;
use std::sync::LazyLock;

use icu_normalizer::{ComposingNormalizerBorrowed, DecomposingNormalizerBorrowed};
use regex::Regex;

static NFKC: ComposingNormalizerBorrowed<'static> = ComposingNormalizerBorrowed::new_nfkc();
static NFKD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfkd();
static NFD: DecomposingNormalizerBorrowed<'static> = DecomposingNormalizerBorrowed::new_nfd();

static IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^\p{L}\p{N}\p{M}'’]").unwrap());
static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]").unwrap());

pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

pub fn trim(value: &str) -> &str {
    value.trim_matches(is_space)
}

pub fn collapse_spaces(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_space = false;
    for c in value.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

pub fn normalize(text: &str) -> Cow<'_, str> {
    NFKC.normalize(text)
}

pub fn decompose_compat(text: &str) -> Cow<'_, str> {
    NFKD.normalize(text)
}

pub fn decompose(text: &str) -> Cow<'_, str> {
    NFD.normalize(text)
}

pub fn fold_text(value: &str) -> String {
    normalize(value).to_lowercase()
}

pub fn is_identifier(text: &str) -> bool {
    IDENTIFIER.is_match(text)
}

pub fn has_tokens(text: &str) -> bool {
    TOKEN.is_match(text)
}

pub fn code_points(value: &str) -> usize {
    value.chars().count()
}

pub fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

pub fn ascii_lower(value: &str) -> String {
    value.to_ascii_lowercase()
}

pub fn is_address(value: &str) -> bool {
    let bad = |c: char| is_space(c) || matches!(c, '@' | '<' | '>' | '(' | ')' | '"' | ',' | ';');
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && !local.chars().any(bad) && !domain.chars().any(bad)
}

pub fn strip_angles(value: &str) -> &str {
    if value.len() >= 2 && value.starts_with('<') && value.ends_with('>') {
        &value[1..value.len() - 1]
    } else {
        value
    }
}
