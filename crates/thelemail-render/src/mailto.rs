use crate::js;
use crate::policy::percent_decode;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mailto {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: Option<String>,
    pub body: Option<String>,
}

fn decode(input: &str) -> String {
    String::from_utf8_lossy(&percent_decode(input)).into_owned()
}

fn addresses(field: &str, into: &mut Vec<String>) {
    for address in decode(field).split(',') {
        let address = js::trim(address);
        if !address.is_empty() && !into.iter().any(|seen| seen.eq_ignore_ascii_case(address)) {
            into.push(address.to_owned());
        }
    }
}

fn lines(text: String) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn parse_mailto(href: &str) -> Option<Mailto> {
    let href = js::trim(href);
    if !js::starts_with_ignore_case(href, "mailto:") {
        return None;
    }
    let rest = &href["mailto:".len()..];
    let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut mailto = Mailto::default();
    addresses(path, &mut mailto.to);
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match decode(key).to_ascii_lowercase().as_str() {
            "to" => addresses(value, &mut mailto.to),
            "cc" => addresses(value, &mut mailto.cc),
            "bcc" => addresses(value, &mut mailto.bcc),
            "subject" if mailto.subject.is_none() => {
                mailto.subject = Some(lines(decode(value)).replace('\n', " "));
            }
            "body" if mailto.body.is_none() => mailto.body = Some(lines(decode(value))),
            _ => {}
        }
    }
    Some(mailto)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_headers_and_percent_encoding() {
        let mailto = parse_mailto(
            "MAILTO:ada@calloway.test,%20ben@calloway.test?cc=cy@calloway.test&bcc=dee@calloway.test&subject=Caf%C3%A9%20plans&body=Line%20one%0D%0ALine%20two",
        )
        .unwrap();
        assert_eq!(mailto.to, ["ada@calloway.test", "ben@calloway.test"]);
        assert_eq!(mailto.cc, ["cy@calloway.test"]);
        assert_eq!(mailto.bcc, ["dee@calloway.test"]);
        assert_eq!(mailto.subject.as_deref(), Some("Café plans"));
        assert_eq!(mailto.body.as_deref(), Some("Line one\nLine two"));
    }

    #[test]
    fn to_header_merges_without_duplicates() {
        let mailto =
            parse_mailto("mailto:ada@calloway.test?to=ADA@calloway.test,ben@calloway.test")
                .unwrap();
        assert_eq!(mailto.to, ["ada@calloway.test", "ben@calloway.test"]);
    }

    #[test]
    fn first_subject_and_body_win_and_unknown_headers_are_dropped() {
        let mailto = parse_mailto(
            "mailto:?subject=a&subject=b&body=x&body=y&in-reply-to=%3Cid%3E&x-evil=1#frag",
        )
        .unwrap();
        assert!(mailto.to.is_empty());
        assert_eq!(mailto.subject.as_deref(), Some("a"));
        assert_eq!(mailto.body.as_deref(), Some("x"));
    }

    #[test]
    fn subject_is_one_line() {
        let mailto = parse_mailto("mailto:a@calloway.test?subject=a%0D%0Ab").unwrap();
        assert_eq!(mailto.subject.as_deref(), Some("a b"));
    }

    #[test]
    fn other_schemes_are_not_mailto() {
        assert_eq!(parse_mailto("https://calloway.test"), None);
        assert_eq!(parse_mailto("mail:a@calloway.test"), None);
    }
}
