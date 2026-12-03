use crate::collections::rules::js_trim;

pub const MAX_LOCAL_PART_LENGTH: usize = 64;
pub const MAX_ADDRESS_LENGTH: usize = 254;

const PLATFORM_DOMAINS: [&str; 2] = ["thelemail.com", "temail.org"];

pub fn is_platform_address(address: &str) -> bool {
    address.rsplit_once('@').is_some_and(|(_, domain)| {
        let domain = domain.trim().trim_end_matches('.');
        PLATFORM_DOMAINS
            .iter()
            .any(|platform| domain.eq_ignore_ascii_case(platform))
    })
}

fn edge(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{c}' | '\u{b}')
}

fn alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

fn hostname(domain: &[u8]) -> bool {
    match domain {
        [] => false,
        [only] => alnum(*only),
        [first, middle @ .., last] => {
            alnum(*first)
                && alnum(*last)
                && middle.iter().all(|b| alnum(*b) || matches!(b, b'.' | b'-'))
        }
    }
}

fn base(local: &[u8]) -> bool {
    match local {
        [] => false,
        [only] => alnum(*only),
        [first, middle @ .., last] => {
            alnum(*first)
                && alnum(*last)
                && middle
                    .iter()
                    .all(|b| alnum(*b) || matches!(b, b'.' | b'_' | b'-'))
        }
    }
}

fn tag_char(b: u8) -> bool {
    alnum(b) || b"!#$%&'*+/=?^_`{|}~.-".contains(&b)
}

fn untagged(local: &str) -> Option<&str> {
    let plus = local.find('+')?;
    let (head, tag) = (&local.as_bytes()[..plus], &local.as_bytes()[plus + 1..]);
    (base(head) && tag.iter().all(|b| tag_char(*b))).then(|| &local[..plus])
}

pub fn canonical(address: &str) -> String {
    let trimmed = address.trim_matches(edge);
    if !trimmed.is_ascii() {
        return trimmed.to_lowercase();
    }
    let s = trimmed.to_ascii_lowercase();
    if s.len() > MAX_ADDRESS_LENGTH {
        return s;
    }
    let Some(at) = s.rfind('@') else {
        return s;
    };
    if at == 0 || at > MAX_LOCAL_PART_LENGTH {
        return s;
    }
    let domain = &s[at + 1..];
    if !hostname(domain.as_bytes()) {
        return s;
    }
    match untagged(&s[..at]) {
        Some(local) => format!("{local}@{domain}"),
        None => s,
    }
}

pub fn is_own_recipient<'a>(address: &str, mine: impl IntoIterator<Item = &'a str>) -> bool {
    let plain = js_trim(address).to_lowercase();
    let canon = canonical(address);
    mine.into_iter().any(|e| {
        let own = js_trim(e).to_lowercase();
        own == plain || own == canon
    })
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Vector {
        input: String,
        canonical: String,
    }

    #[test]
    fn tags_are_stripped_like_the_platform() {
        let raw = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web-client/packages/core/src/mail/fixtures/recipient_address_vectors.json"
        ))
        .expect("vectors");
        let vectors: Vec<Vector> = serde_json::from_slice(&raw).expect("json");
        assert!(vectors.len() > 30);
        for v in &vectors {
            let once = canonical(&v.input);
            assert_eq!(once, v.canonical, "{:?}", v.input);
            assert_eq!(canonical(&once), once, "{:?} is not idempotent", v.input);
        }
    }
}
