use super::IcalError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Property {
    pub name: String,
    pub params: Vec<(String, Vec<String>)>,
    pub value: String,
}

impl Property {
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, values)| values.first())
            .map(String::as_str)
    }
}

pub(super) fn unfold(text: &str) -> Result<Vec<String>, IcalError> {
    let mut lines: Vec<String> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let (line, tail) = match rest.find(['\r', '\n']) {
            Some(at) => {
                let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
                (&rest[..at], &rest[at + skip..])
            }
            None => (rest, ""),
        };
        rest = tail;
        if let Some(continued) = line.strip_prefix([' ', '\t']) {
            let Some(last) = lines.last_mut() else {
                return Err(IcalError::Malformed);
            };
            last.push_str(continued);
        } else if !line.is_empty() {
            if lines.len() >= super::MAX_LINES {
                return Err(IcalError::TooManyLines);
            }
            lines.push(line.to_owned());
        }
    }
    Ok(lines)
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

pub(super) fn parse_line(line: &str) -> Result<Property, IcalError> {
    let end = line
        .find(|c: char| !name_char(c))
        .ok_or(IcalError::Malformed)?;
    if end == 0 {
        return Err(IcalError::Malformed);
    }
    let name = line[..end].to_ascii_uppercase();
    let mut rest = &line[end..];
    let mut params = Vec::new();
    loop {
        if let Some(value) = rest.strip_prefix(':') {
            return Ok(Property {
                name,
                params,
                value: value.to_owned(),
            });
        }
        let after = rest.strip_prefix(';').ok_or(IcalError::Malformed)?;
        let key_end = after
            .find(|c: char| !name_char(c))
            .ok_or(IcalError::Malformed)?;
        if key_end == 0 || !after[key_end..].starts_with('=') {
            return Err(IcalError::Malformed);
        }
        let key = after[..key_end].to_ascii_uppercase();
        rest = &after[key_end + 1..];
        let mut values = Vec::new();
        loop {
            let (value, tail) = param_value(rest)?;
            values.push(caret_decode(value));
            rest = tail;
            match rest.strip_prefix(',') {
                Some(next) => rest = next,
                None => break,
            }
        }
        params.push((key, values));
    }
}

fn param_value(input: &str) -> Result<(&str, &str), IcalError> {
    if let Some(quoted) = input.strip_prefix('"') {
        let close = quoted.find('"').ok_or(IcalError::Malformed)?;
        let tail = &quoted[close + 1..];
        if !tail.is_empty() && !tail.starts_with([';', ':', ',']) {
            return Err(IcalError::Malformed);
        }
        return Ok((&quoted[..close], tail));
    }
    let end = input
        .find([';', ':', ',', '"'])
        .ok_or(IcalError::Malformed)?;
    if input[end..].starts_with('"') {
        return Err(IcalError::Malformed);
    }
    Ok((&input[..end], &input[end..]))
}

fn caret_decode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('^') => out.push('^'),
            Some('\'') => out.push('"'),
            Some(other) => {
                out.push('^');
                out.push(other);
            }
            None => out.push('^'),
        }
    }
    out
}

pub(super) fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(e @ ('\\' | ';' | ',')) => out.push(e),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfolds_crlf_lf_and_bare_cr() {
        let lines = unfold("A:1\r\n  x\nB:2\rC:3\r\n\tz\r\n\r\n").unwrap();
        assert_eq!(lines, vec!["A:1 x", "B:2", "C:3z"]);
    }

    #[test]
    fn refuses_leading_continuation() {
        assert_eq!(unfold(" A:1\r\n"), Err(IcalError::Malformed));
    }

    #[test]
    fn splits_params_respecting_quotes() {
        let p = parse_line("ATTENDEE;CN=\"Bruno: the second\";ROLE=REQ-PARTICIPANT;DELEGATED-TO=\"mailto:a@b\",\"mailto:c@d\":mailto:bruno@thelemail.test").unwrap();
        assert_eq!(p.name, "ATTENDEE");
        assert_eq!(p.param("CN"), Some("Bruno: the second"));
        assert_eq!(p.params[2].1, vec!["mailto:a@b", "mailto:c@d"]);
        assert_eq!(p.value, "mailto:bruno@thelemail.test");
    }

    #[test]
    fn decodes_caret_escapes() {
        let p = parse_line("X;CN=a^'b^'^nc^^:v").unwrap();
        assert_eq!(p.param("CN"), Some("a\"b\"\nc^"));
    }

    #[test]
    fn refuses_broken_lines() {
        for line in [
            "NOCOLON",
            ":value",
            "A;:v",
            "A;B:v",
            "A;B=\"open:v",
            "A;B=\"x\"y:v",
            "A;B=x\"y:v",
            "A B:v",
        ] {
            assert_eq!(parse_line(line), Err(IcalError::Malformed), "{line}");
        }
    }

    #[test]
    fn unescapes_text_like_ical_js() {
        assert_eq!(
            unescape_text(r"a\, b\; c\\d\ne\Nf\:g"),
            "a, b; c\\d\ne\nf\\:g"
        );
    }
}
