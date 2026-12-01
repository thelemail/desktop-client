const PROTOCOLS: [&str; 10] = [
    "http", "https", "ftp", "ftps", "mailto", "tel", "callto", "sms", "cid", "xmpp",
];

pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{20}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{180E}'
            | '\u{2000}'..='\u{2029}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

pub fn is_allowed_uri(uri: &str) -> bool {
    if uri.is_empty() {
        return true;
    }
    let uri: String = uri.chars().filter(|&c| !is_space(c)).collect();
    let Some(first) = uri.chars().next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return true;
    }
    if let Some((scheme, _)) = uri.split_once(':')
        && PROTOCOLS
            .iter()
            .any(|protocol| scheme.eq_ignore_ascii_case(protocol))
    {
        return true;
    }
    let run = uri
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
        .unwrap_or(uri.len());
    uri[1..run].contains(|c: char| c.is_ascii_digit()) || !uri[run..].starts_with(':')
}

pub fn should_auto_link(url: &str) -> bool {
    let scheme_len = url
        .char_indices()
        .take_while(|&(i, c)| {
            if i == 0 {
                c.is_ascii_alphabetic()
            } else {
                c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')
            }
        })
        .count();
    let has_scheme = scheme_len > 0 && url[scheme_len..].starts_with(':');
    if has_scheme && (url[scheme_len..].starts_with("://") || !url.contains('@')) {
        return true;
    }
    let host = match url.rsplit_once('@') {
        Some((_, host)) => host,
        None => url,
    };
    let host = host.split(['/', '?', '#', ':']).next().unwrap_or_default();
    if is_ipv4(host) {
        return false;
    }
    host.contains('.')
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}
