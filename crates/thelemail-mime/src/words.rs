use crate::body::decode_charset;
use crate::postal_text::is_js_whitespace;

const MARKER: &str = "__\u{0}JOIN\u{0}__";

struct Word<'a> {
    end: usize,
    charset: &'a str,
    encoding: char,
    text: &'a str,
}

fn word_at(s: &str, at: usize, charset_ok: fn(char) -> bool) -> Option<Word<'_>> {
    let rest = s.get(at..)?.strip_prefix("=?")?;
    let charset_len = rest.find('?')?;
    let charset = &rest[..charset_len];
    if charset.is_empty() || !charset.chars().all(charset_ok) {
        return None;
    }
    let rest = &rest[charset_len + 1..];
    let encoding = rest.chars().next()?;
    if !matches!(encoding, 'Q' | 'q' | 'B' | 'b') {
        return None;
    }
    let rest = rest[1..].strip_prefix('?')?;
    let text_len = rest.find('?')?;
    rest[text_len + 1..].strip_prefix('=')?;
    let text = &rest[..text_len];
    let end = at + 2 + charset_len + 1 + 1 + 1 + text_len + 2;
    Some(Word {
        end,
        charset,
        encoding,
        text,
    })
}

fn any_charset(c: char) -> bool {
    c != '?'
}

fn word_charset(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '*')
}

fn skip_space(s: &str, mut at: usize) -> usize {
    while let Some(c) = s[at..].chars().next() {
        if !is_js_whitespace(c) {
            break;
        }
        at += c.len_utf8();
    }
    at
}

fn scan(s: &str, mut step: impl FnMut(&str, usize) -> Option<(usize, String)>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while at < s.len() {
        if let Some((end, replacement)) = step(s, at) {
            out.push_str(&replacement);
            at = end;
            continue;
        }
        let c = s[at..].chars().next().unwrap_or_default();
        out.push(c);
        at += c.len_utf8();
    }
    out
}

fn is_b(c: char) -> bool {
    matches!(c, 'B' | 'b')
}

fn is_q(c: char) -> bool {
    matches!(c, 'Q' | 'q')
}

fn join_pass(s: &str, join: bool, kind: fn(char) -> bool, base64: bool) -> String {
    scan(s, |s, at| {
        let left = word_at(s, at, any_charset).filter(|w| kind(w.encoding))?;
        let next = skip_space(s, left.end);
        let right = word_at(s, next, any_charset).filter(|w| kind(w.encoding))?;
        let matched = &s[at..next];
        let joinable = left.charset == right.charset
            && (!base64
                || (left.text.encode_utf16().count() % 4 == 0 && !left.text.ends_with('=')));
        if join && joinable {
            Some((next, format!("{}{MARKER}", &s[at..left.end])))
        } else {
            Some((next, matched.to_owned()))
        }
    })
}

fn encoded_head(s: &str, at: usize) -> Option<usize> {
    let rest = s.get(at..)?.strip_prefix("=?")?;
    let charset_len = rest.find('?')?;
    if charset_len == 0 {
        return None;
    }
    let rest = &rest[charset_len + 1..];
    let encoding = rest.chars().next()?;
    if !(is_b(encoding) || is_q(encoding)) {
        return None;
    }
    rest[1..].strip_prefix('?')?;
    Some(at + 2 + charset_len + 1 + 1 + 1)
}

fn marker_pass(s: &str) -> String {
    scan(s, |s, at| {
        let rest = &s[at..];
        let after = if rest.starts_with("?=") && rest[2..].starts_with(MARKER) {
            at + 2 + MARKER.len()
        } else if rest.starts_with(MARKER) {
            at + MARKER.len()
        } else {
            return None;
        };
        Some((encoded_head(s, after).unwrap_or(after), String::new()))
    })
}

fn gap_pass(s: &str) -> String {
    scan(s, |s, at| {
        let left = word_at(s, at, any_charset)?;
        let next = skip_space(s, left.end);
        if next == left.end {
            return None;
        }
        word_at(s, next, any_charset)?;
        Some((next, s[at..left.end].to_owned()))
    })
}

fn decode_pass(s: &str) -> String {
    scan(s, |s, at| {
        let w = word_at(s, at, word_charset)?;
        Some((w.end, decode_word(w.charset, w.encoding, w.text)))
    })
}

pub fn decode_words(raw: &str) -> String {
    let mut join = true;
    loop {
        let result = join_pass(raw, join, is_b, true);
        let result = join_pass(&result, join, is_q, false);
        let result = marker_pass(&result);
        let result = gap_pass(&result);
        let result = decode_pass(&result);
        if join && result.contains('\u{FFFD}') {
            join = false;
            continue;
        }
        return result;
    }
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

fn collapse_qp_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with('=') {
            let next = skip_space(text, at + 1);
            if next > at + 1 && text.as_bytes().get(next).copied().and_then(hex).is_some() {
                out.push('=');
                at = next;
                continue;
            }
        }
        let c = text[at..].chars().next().unwrap_or_default();
        out.push(c);
        at += c.len_utf8();
    }
    out
}

fn decode_word(charset: &str, encoding: char, text: &str) -> String {
    let charset = charset.split('*').next().unwrap_or_default();
    let bytes = match encoding.to_ascii_uppercase() {
        'Q' => {
            let text: String = collapse_qp_spaces(text)
                .chars()
                .map(|c| {
                    if c == '_' || is_js_whitespace(c) {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            let buf = text.as_bytes();
            let mut out = Vec::with_capacity(buf.len());
            let mut i = 0;
            while i < buf.len() {
                if buf[i] == b'='
                    && let (Some(hi), Some(lo)) = (
                        buf.get(i + 1).copied().and_then(hex),
                        buf.get(i + 2).copied().and_then(hex),
                    )
                {
                    out.push(hi << 4 | lo);
                    i += 3;
                    continue;
                }
                out.push(buf[i]);
                i += 1;
            }
            out
        }
        'B' => {
            let kept: String = text
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
                .collect();
            decode_base64(&kept)
        }
        _ => text.as_bytes().to_vec(),
    };
    decode_charset(Some(charset), &bytes)
}

fn base64_index(c: u8) -> u8 {
    match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => 0,
    }
}

fn decode_base64(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let n = b.len();
    let mut size = n.div_ceil(4) * 3;
    match n % 4 {
        3 => size -= 1,
        2 => size -= 2,
        _ if n > 0 && b[n - 1] == b'=' => {
            size -= 1;
            if n > 1 && b[n - 2] == b'=' {
                size -= 1;
            }
        }
        _ => {}
    }
    let at = |i: usize| b.get(i).map_or(0, |&c| base64_index(c));
    let mut out = Vec::with_capacity(size);
    for i in (0..n).step_by(4) {
        let (e1, e2, e3, e4) = (at(i), at(i + 1), at(i + 2), at(i + 3));
        for byte in [
            e1 << 2 | e2 >> 4,
            (e2 & 15) << 4 | e3 >> 2,
            (e3 & 3) << 6 | (e4 & 63),
        ] {
            if out.len() < size {
                out.push(byte);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_words_decode() {
        assert_eq!(decode_words("=?UTF-8?B?w6ljaG8=?="), "écho");
        assert_eq!(decode_words("=?ISO-8859-1?Q?caf=E9?= time"), "café time");
        assert_eq!(
            decode_words("=?UTF-8?Q?a?= =?UTF-8?Q?b?="),
            "ab",
            "whitespace between adjacent encoded words is dropped"
        );
        assert_eq!(decode_words("x =?UTF-8?Q?a_b?= y"), "x a b y");
    }

    #[test]
    fn split_base64_words_are_joined_before_decoding() {
        assert_eq!(decode_words("=?UTF-8?B?4oKs?= =?UTF-8?B?w6k=?="), "€é");
        assert_eq!(decode_words("=?UTF-8?B?w6nD?= =?UTF-8?B?qQ==?="), "éé");
    }

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(decode_words("  Hello  "), "  Hello  ");
        assert_eq!(decode_words(""), "");
    }
}
