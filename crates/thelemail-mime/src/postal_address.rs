use crate::postal_text::{is_js_whitespace, js_trim};
use crate::words::decode_words;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PostalAddress {
    pub name: String,
    pub address: String,
    pub group: Option<Vec<PostalAddress>>,
}

const MAX_GROUP_DEPTH: usize = 50;

#[derive(Clone)]
struct Token {
    operator: bool,
    value: String,
    no_break: bool,
}

fn closing(c: char) -> Option<Option<char>> {
    match c {
        '"' => Some(Some('"')),
        '(' => Some(Some(')')),
        '<' => Some(Some('>')),
        ':' => Some(Some(';')),
        ',' | ';' => Some(None),
        _ => None,
    }
}

fn tokenize(s: &str) -> Vec<Token> {
    let chars: Vec<char> = s.chars().collect();
    let mut list: Vec<Token> = Vec::new();
    let mut open_text: Option<usize> = None;
    let mut expecting: Option<char> = None;
    let mut escaped = false;
    for (i, &chr) in chars.iter().enumerate() {
        let next = chars.get(i + 1).copied();
        if !escaped {
            if expecting == Some(chr) {
                let no_break =
                    next.is_some_and(|n| !matches!(n, ' ' | '\t' | '\r' | '\n' | ',' | ';'));
                list.push(Token {
                    operator: true,
                    value: chr.to_string(),
                    no_break,
                });
                open_text = None;
                expecting = None;
                continue;
            }
            if expecting.is_none()
                && let Some(end) = closing(chr)
            {
                list.push(Token {
                    operator: true,
                    value: chr.to_string(),
                    no_break: false,
                });
                open_text = None;
                expecting = end;
                continue;
            }
            if expecting == Some('"') && chr == '\\' {
                escaped = true;
                continue;
            }
        }
        let at = *open_text.get_or_insert_with(|| {
            list.push(Token {
                operator: false,
                value: String::new(),
                no_break: false,
            });
            list.len() - 1
        });
        let chr = if chr == '\n' { ' ' } else { chr };
        if chr as u32 >= 0x21 || chr == ' ' || chr == '\t' {
            list[at].value.push(chr);
        }
        escaped = false;
    }
    list.into_iter()
        .filter_map(|mut t| {
            t.value = js_trim(&t.value).to_owned();
            (!t.value.is_empty()).then_some(t)
        })
        .collect()
}

pub fn parse_postal_addresses(s: &str) -> Vec<PostalAddress> {
    parse_at(s, 0)
}

fn parse_at(s: &str, depth: usize) -> Vec<PostalAddress> {
    if depth > MAX_GROUP_DEPTH {
        return Vec::new();
    }
    let mut groups: Vec<Vec<Token>> = Vec::new();
    let mut current: Vec<Token> = Vec::new();
    for t in tokenize(s) {
        if t.operator && (t.value == "," || t.value == ";") {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(t);
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
        .into_iter()
        .flat_map(|g| handle_address(&g, depth))
        .collect()
}

fn simple_address(s: &str) -> bool {
    let mut parts = s.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty() && !domain.is_empty() && !s.chars().any(is_js_whitespace)
}

fn encoded_only(s: &str) -> bool {
    s.len() >= 4 && s.starts_with("=?") && s.ends_with('=') && !s[2..s.len() - 1].contains('=')
}

fn ascii_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn boundary(s: &str, at: usize) -> bool {
    ascii_word(s[..at].chars().next_back()) != ascii_word(s[at..].chars().next())
}

fn embedded_address(s: &str) -> Option<(usize, usize)> {
    let starts = s
        .char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(s.len()));
    for p in starts {
        let mut q = p;
        while let Some(c) = s[q..].chars().next().filter(|&c| is_js_whitespace(c)) {
            q += c.len_utf8();
        }
        if !boundary(s, q) {
            continue;
        }
        let Some(at_rel) = s[q..].find(|c: char| c == '@' || is_js_whitespace(c)) else {
            continue;
        };
        let at = q + at_rel;
        if at == q || !s[at..].starts_with('@') {
            continue;
        }
        let mut end = at + 1;
        while let Some(c) = s[end..].chars().next().filter(|&c| !is_js_whitespace(c)) {
            end += c.len_utf8();
        }
        let mut y = end;
        let found = loop {
            if y <= at + 1 {
                break None;
            }
            if boundary(s, y) {
                break Some(y);
            }
            y -= s[..y].chars().next_back().map_or(1, char::len_utf8);
        };
        let Some(y) = found else {
            continue;
        };
        let mut stop = y;
        while let Some(c) = s[stop..].chars().next().filter(|&c| is_js_whitespace(c)) {
            stop += c.len_utf8();
        }
        return Some((p, stop));
    }
    None
}

fn contains_angle_address(s: &str) -> bool {
    let mut rest = s;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(['<', '>']) else {
            return false;
        };
        let inner = &after[..close];
        if after[close..].starts_with('>')
            && inner
                .char_indices()
                .any(|(k, c)| c == '@' && k > 0 && k + 1 < inner.len())
        {
            return true;
        }
        rest = after;
    }
    false
}

fn handle_address(tokens: &[Token], depth: usize) -> Vec<PostalAddress> {
    let mut is_group = false;
    let mut state = "text";
    let mut address: Vec<String> = Vec::new();
    let mut comment: Vec<String> = Vec::new();
    let mut group: Vec<String> = Vec::new();
    let mut text: Vec<String> = Vec::new();
    let mut quoted: Vec<bool> = Vec::new();
    let mut inside = false;
    for (i, t) in tokens.iter().enumerate() {
        if t.operator {
            match t.value.as_str() {
                "<" => (state, inside) = ("address", false),
                "(" => (state, inside) = ("comment", false),
                ":" => (state, is_group, inside) = ("group", true, false),
                "\"" => {
                    inside = !inside;
                    state = "text";
                }
                _ => (state, inside) = ("text", false),
            }
            continue;
        }
        let mut value = t.value.clone();
        if state == "address"
            && let Some(lt) = value.find('<')
        {
            value = value[lt + 1..]
                .trim_start_matches(is_js_whitespace)
                .to_owned();
        }
        let list = match state {
            "address" => &mut address,
            "comment" => &mut comment,
            "group" => &mut group,
            _ => &mut text,
        };
        if i > 0 && tokens[i - 1].no_break && !list.is_empty() {
            list.last_mut().expect("non-empty").push_str(&value);
            if state == "text"
                && inside
                && let Some(last) = quoted.last_mut()
            {
                *last = true;
            }
            continue;
        }
        list.push(value);
        if state == "text" {
            quoted.push(inside);
        }
    }
    if text.is_empty() && !comment.is_empty() {
        text = std::mem::take(&mut comment);
    }
    if is_group {
        let mut members = Vec::new();
        if !group.is_empty() {
            for m in parse_at(&group.join(","), depth + 1) {
                match m.group {
                    Some(inner) => members.extend(inner),
                    None => members.push(m),
                }
            }
        }
        return vec![PostalAddress {
            name: decode_words(&text.join(" ")),
            address: String::new(),
            group: Some(members),
        }];
    }
    let was_quoted = |quoted: &[bool], i: usize| quoted.get(i).copied().unwrap_or(false);
    if address.is_empty() && !text.is_empty() {
        for i in (0..text.len()).rev() {
            if !was_quoted(&quoted, i) && simple_address(&text[i]) {
                address = vec![text.remove(i)];
                if i < quoted.len() {
                    quoted.remove(i);
                }
                break;
            }
        }
        if address.is_empty() {
            for i in (0..text.len()).rev() {
                if was_quoted(&quoted, i) {
                    continue;
                }
                if let Some((start, end)) = embedded_address(&text[i]) {
                    address = vec![js_trim(&text[i][start..end]).to_owned()];
                    text[i] =
                        js_trim(&format!("{} {}", &text[i][..start], &text[i][end..])).to_owned();
                    break;
                }
                text[i] = js_trim(&text[i]).to_owned();
            }
        }
    }
    if text.is_empty() && !comment.is_empty() {
        text = comment;
    }
    if address.len() > 1 {
        let rest = address.split_off(1);
        text.extend(rest);
    }
    let joined_text = text.join(" ");
    let joined_address = address.join(" ");
    if joined_address.is_empty() && encoded_only(js_trim(&joined_text)) {
        let decoded = decode_words(&joined_text);
        if contains_angle_address(&decoded) {
            let parsed = parse_postal_addresses(&decoded);
            if !parsed.is_empty() {
                return parsed;
            }
        }
        return vec![PostalAddress {
            name: decoded,
            ..PostalAddress::default()
        }];
    }
    let mut out = PostalAddress {
        address: if joined_address.is_empty() {
            joined_text.clone()
        } else {
            joined_address.clone()
        },
        name: decode_words(if joined_text.is_empty() {
            &joined_address
        } else {
            &joined_text
        }),
        group: None,
    };
    if out.address == out.name {
        if out.address.contains('@') {
            out.name.clear();
        } else {
            out.address.clear();
        }
    }
    vec![out]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(s: &str) -> Vec<(String, String)> {
        parse_postal_addresses(s)
            .into_iter()
            .map(|a| (a.name, a.address))
            .collect()
    }

    #[test]
    fn names_comments_and_bare_addresses() {
        assert_eq!(
            pairs("\"Calloway, Mara\" (harbour) <mara@thelemail.test>, Ivo ivo@thelemail.test"),
            vec![
                (
                    "Calloway, Mara".to_owned(),
                    "mara@thelemail.test".to_owned()
                ),
                ("Ivo".to_owned(), "ivo@thelemail.test".to_owned()),
            ]
        );
    }

    #[test]
    fn quoted_addresses_are_never_promoted() {
        assert_eq!(
            pairs("\"quoted@evil.test\" <real@thelemail.test>"),
            vec![(
                "quoted@evil.test".to_owned(),
                "real@thelemail.test".to_owned()
            )]
        );
    }

    #[test]
    fn groups_flatten_nested_members() {
        let parsed =
            parse_postal_addresses("Team: one@thelemail.test, Inner: two@thelemail.test;;");
        assert_eq!(parsed.len(), 1);
        let members = parsed[0].group.as_ref().expect("group");
        assert_eq!(members.len(), 2);
    }
}
