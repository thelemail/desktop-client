use url::Url;

pub const MAX_TOKEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Invite(String),
    ForwardingConfirm(String),
    NotificationEmailConfirm(String),
}

pub fn parse(raw: &str, web_origin: &str) -> Option<Link> {
    let url = Url::parse(raw.trim()).ok()?;
    let origin = Url::parse(web_origin).ok()?;
    let same_origin = url.scheme() == origin.scheme()
        && url.host_str() == origin.host_str()
        && url.port_or_known_default() == origin.port_or_known_default();
    if !same_origin || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let segments: Vec<&str> = url.path_segments()?.collect();
    match segments.as_slice() {
        ["invite", token] if url.query().is_none() => {
            usable(token).then(|| Link::Invite((*token).to_owned()))
        }
        ["forwarding", "confirm"] => query_token(&url).map(Link::ForwardingConfirm),
        ["notification-email", "confirm"] => query_token(&url).map(Link::NotificationEmailConfirm),
        _ => None,
    }
}

pub fn usable(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn query_token(url: &Url) -> Option<String> {
    let mut pairs = url.query_pairs();
    let (key, value) = pairs.next()?;
    if key != "token" || pairs.next().is_some() || !usable(&value) {
        return None;
    }
    Some(value.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROD: &str = "https://app.thelemail.com";
    const DEV: &str = "http://localhost:5175";

    #[test]
    fn the_three_links_on_the_web_origin_are_recognised() {
        assert_eq!(
            parse("https://app.thelemail.com/invite/aB3_-x", PROD),
            Some(Link::Invite("aB3_-x".into()))
        );
        assert_eq!(
            parse(
                "https://app.thelemail.com/forwarding/confirm?token=f1_",
                PROD
            ),
            Some(Link::ForwardingConfirm("f1_".into()))
        );
        assert_eq!(
            parse(
                "  https://APP.thelemail.com:443/notification-email/confirm?token=n-1  ",
                PROD
            ),
            Some(Link::NotificationEmailConfirm("n-1".into()))
        );
        assert_eq!(
            parse("http://localhost:5175/invite/t", DEV),
            Some(Link::Invite("t".into()))
        );
        assert_eq!(
            parse("https://app.thelemail.com/invite/t#frag", PROD),
            Some(Link::Invite("t".into()))
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let long = format!("https://app.thelemail.com/invite/{}", "a".repeat(129));
        for raw in [
            "",
            "invite/abc",
            "/invite/abc",
            "http://app.thelemail.com/invite/abc",
            "https://app.thelemail.com.evil.test/invite/abc",
            "https://evil.test/invite/abc",
            "https://evil.test/?u=https://app.thelemail.com/invite/abc",
            "https://user@app.thelemail.com/invite/abc",
            "https://app.thelemail.com:8443/invite/abc",
            "thelemail://invite/abc",
            "https://app.thelemail.com/invite/",
            "https://app.thelemail.com/invite/abc/",
            "https://app.thelemail.com/invite/abc/def",
            "https://app.thelemail.com//invite/abc",
            "https://app.thelemail.com/invite/ab%2Fc",
            "https://app.thelemail.com/invite/ab.c",
            "https://app.thelemail.com/invite/abc?next=/u/0",
            "https://app.thelemail.com/u/0/mail/inbox",
            "https://app.thelemail.com/forwarding/confirm",
            "https://app.thelemail.com/forwarding/confirm?token=",
            "https://app.thelemail.com/forwarding/confirm?token=a&token=b",
            "https://app.thelemail.com/forwarding/confirm?token=a&next=b",
            "https://app.thelemail.com/forwarding/confirm?t=a",
            "https://app.thelemail.com/forwarding/confirm?token=a%20b",
            "https://app.thelemail.com/notification-email/confirm/?token=a",
            &long,
        ] {
            assert_eq!(parse(raw, PROD), None, "{raw}");
        }
        assert_eq!(
            parse("https://app.thelemail.com/invite/abc", "nonsense"),
            None
        );
        assert_eq!(parse("http://localhost:5176/invite/abc", DEV), None);
    }

    #[test]
    fn tokens_are_base64url_up_to_the_server_limit() {
        assert!(usable(&"A".repeat(MAX_TOKEN)));
        assert!(!usable(&"A".repeat(MAX_TOKEN + 1)));
        assert!(!usable(""));
        assert!(!usable("a=b"));
        assert!(!usable("a+b"));
    }
}
