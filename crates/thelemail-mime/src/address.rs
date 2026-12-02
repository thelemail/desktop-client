const MAX_DISPLAY_LENGTH: usize = 255;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedMailbox {
    pub name: String,
    pub address: String,
}

fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

fn strip_controls(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(
            |&c| !matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}'),
        )
        .collect()
}

fn utf16_prefix(s: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        units += c.len_utf16();
        if units > max_units {
            return &s[..i];
        }
    }
    s
}

pub fn sanitize_display_name(value: &str) -> String {
    let stripped = strip_controls(value);
    let cleaned = js_trim(&stripped);
    let units: usize = cleaned.chars().map(char::len_utf16).sum();
    if units > MAX_DISPLAY_LENGTH {
        js_trim(utf16_prefix(cleaned, MAX_DISPLAY_LENGTH)).to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn unfold(input: &str) -> String {
    let mut lf = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            lf.push('\n');
        } else {
            lf.push(c);
        }
    }
    let mut out = String::with_capacity(lf.len());
    let mut chars = lf.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' && matches!(chars.peek(), Some(' ' | '\t')) {
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

fn unquote(value: &str) -> String {
    let trimmed = js_trim(value);
    if trimmed.chars().count() < 2 || !trimmed.starts_with('"') || !trimmed.ends_with('"') {
        return trimmed.to_owned();
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(c);
    }
    js_trim(&out).to_owned()
}

pub fn split_address_list(input: &str) -> Vec<String> {
    let source = unfold(input);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut angled = false;
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                current.push(ch);
                current.push(next);
                continue;
            }
            if ch == '"' {
                quoted = false;
            }
            current.push(ch);
            continue;
        }
        match ch {
            '"' => quoted = true,
            '<' => angled = true,
            '>' => angled = false,
            ',' | ';' | '\n' if !angled => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(ch);
    }
    parts.push(current);
    parts
        .iter()
        .map(|p| js_trim(p))
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn inside_mailbox(value: &str) -> bool {
    let mut quoted = false;
    let mut angled = false;
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if quoted {
            if ch == '\\' {
                chars.next();
            } else if ch == '"' {
                quoted = false;
            }
            continue;
        }
        match ch {
            '"' => quoted = true,
            '<' => angled = true,
            '>' => angled = false,
            _ => {}
        }
    }
    quoted || angled
}

pub fn parse_mailbox(input: &str) -> ParsedMailbox {
    let unfolded = unfold(input);
    let raw = js_trim(&unfolded);
    if let Some(open) = raw.rfind('<')
        && raw.ends_with('>')
        && open < raw.len() - 1
    {
        let address = js_trim(&raw[open + 1..raw.len() - 1]);
        if !address.contains(['<', '>']) {
            return ParsedMailbox {
                name: sanitize_display_name(&unquote(&raw[..open])),
                address: strip_controls(address),
            };
        }
    }
    ParsedMailbox {
        name: String::new(),
        address: sanitize_display_name(raw),
    }
}

pub fn parse_address_list(input: &str) -> Vec<ParsedMailbox> {
    split_address_list(input)
        .iter()
        .map(|p| parse_mailbox(p))
        .collect()
}

pub fn is_email(value: &str) -> bool {
    let value = js_trim(value);
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    let clean = |s: &str| !s.is_empty() && !s.chars().any(|c| js_space(c) || c == '@');
    let Some((name, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    clean(local) && clean(name) && clean(tld)
}
