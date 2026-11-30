use super::tiers::{Channel, OfficialFacts, Signature, SignatureState};
use crate::directory::official::{is_official_address, is_official_fingerprint};
use crate::directory::roots::js_trim;

const MAX_DISPLAY_LENGTH: usize = 255;

fn header_block(mime: &str) -> Option<&str> {
    let name_len = mime
        .bytes()
        .take_while(|b| matches!(b, b'!'..=b'9' | b';'..=b'~'))
        .count();
    if name_len == 0 || mime.as_bytes().get(name_len) != Some(&b':') {
        return None;
    }
    let end = ["\r\n\r\n", "\n\n", "\r\n\n", "\n\r\n"]
        .iter()
        .filter_map(|sep| mime.find(sep))
        .min()
        .unwrap_or(mime.len());
    Some(mime[..end].trim_end_matches(['\r', '\n']))
}

fn unfold(headers: &str) -> String {
    let mut out = String::with_capacity(headers.len());
    let mut chars = headers.chars().peekable();
    while let Some(c) = chars.next() {
        let newline = match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                true
            }
            '\n' => true,
            _ => false,
        };
        if !newline {
            out.push(c);
            continue;
        }
        if matches!(chars.peek(), Some(' ' | '\t')) {
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push('\n');
        }
    }
    out
}

fn header_value(headers: &str, name: &str) -> Option<String> {
    let needle = format!("{}:", name.to_lowercase());
    unfold(headers)
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .find(|line| line.to_lowercase().starts_with(&needle))
        .map(|line| js_trim(&line[needle.len()..]).to_owned())
}

fn control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}')
}

fn strip_controls(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !control(*c))
        .collect()
}

fn sanitize_display(value: &str) -> String {
    let cleaned = strip_controls(value);
    let cleaned = js_trim(&cleaned);
    let units: Vec<u16> = cleaned.encode_utf16().collect();
    if units.len() <= MAX_DISPLAY_LENGTH {
        return cleaned.to_owned();
    }
    js_trim(&String::from_utf16_lossy(&units[..MAX_DISPLAY_LENGTH])).to_owned()
}

fn mailbox_address(input: &str) -> String {
    let unfolded = unfold(&input.replace("\r\n", "\n").replace('\r', "\n"));
    let raw = js_trim(&unfolded);
    if let Some(open) = raw.rfind('<')
        && raw.ends_with('>')
    {
        let address = js_trim(&raw[open + 1..raw.len() - 1]);
        if !address.contains(['<', '>']) {
            return strip_controls(address);
        }
    }
    sanitize_display(raw)
}

pub fn signed_from_address(mime: Option<&str>) -> Option<String> {
    let headers = header_block(mime?)?;
    let from = header_value(headers, "from").filter(|f| !f.is_empty())?;
    let address = mailbox_address(&from);
    (!address.is_empty()).then(|| address.to_lowercase())
}

pub fn official_facts(
    sender_address: &str,
    channel: Channel,
    signature: Option<&Signature>,
    signed_mime: Option<&str>,
) -> OfficialFacts {
    if !is_official_address(sender_address) {
        return OfficialFacts::default();
    }
    let signed_by_official = signature.is_some_and(|s| {
        s.state == SignatureState::Valid
            && is_official_fingerprint(s.key_fingerprint_hex.as_deref())
    });
    let signed_from = signed_from_address(signed_mime);
    OfficialFacts {
        claimed: true,
        signed_by_official,
        header_bound: signed_from.as_deref()
            == Some(js_trim(sender_address).to_lowercase().as_str()),
        channel_ok: channel == Channel::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_from_header_is_read_from_the_signed_headers_only() {
        let mime =
            "Subject: hi\r\nFrom: Thelemail\r\n <No-Reply@thel.email>\r\n\r\nFrom: x@evil.test";
        assert_eq!(
            signed_from_address(Some(mime)).as_deref(),
            Some("no-reply@thel.email")
        );
        assert_eq!(
            signed_from_address(Some("from: plain@thel.email\n\nbody")).as_deref(),
            Some("plain@thel.email")
        );
        assert_eq!(signed_from_address(Some("\r\nFrom: a@b.c")), None);
        assert_eq!(signed_from_address(Some("no headers here")), None);
        assert_eq!(signed_from_address(Some("Subject: hi\r\n\r\n")), None);
        assert_eq!(signed_from_address(None), None);
    }

    #[test]
    fn an_unofficial_address_claims_nothing() {
        assert_eq!(
            official_facts("no-reply@thelemail.com", Channel::Internal, None, None),
            OfficialFacts::default()
        );
        let facts = official_facts(
            " No-Reply@thel.email ",
            Channel::InboundExternal,
            None,
            Some("From: no-reply@thel.email\r\n\r\n"),
        );
        assert!(facts.claimed && facts.header_bound);
        assert!(!facts.signed_by_official && !facts.channel_ok);
    }
}
