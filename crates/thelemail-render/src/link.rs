use url::Url;

use crate::js;
use crate::mailto::{Mailto, parse_mailto};
use crate::tracking::strip_tracking_params;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkAction {
    Open(Url),
    Compose(Mailto),
    Refuse,
}

pub fn link_action(href: &str, strip_tracking: bool) -> LinkAction {
    let href = js::trim(href);
    let Ok(url) = Url::parse(href) else {
        return LinkAction::Refuse;
    };
    match url.scheme() {
        "mailto" => parse_mailto(href).map_or(LinkAction::Refuse, LinkAction::Compose),
        "http" | "https" if url.host().is_some() => {
            if !strip_tracking {
                return LinkAction::Open(url);
            }
            Url::parse(&strip_tracking_params(href)).map_or(LinkAction::Refuse, LinkAction::Open)
        }
        _ => LinkAction::Refuse,
    }
}

pub fn link_preview(href: &str, strip_tracking: bool) -> Option<String> {
    match link_action(href, strip_tracking) {
        LinkAction::Open(url) => Some(url.into()),
        LinkAction::Compose(_) => Some(js::trim(href).to_owned()),
        LinkAction::Refuse => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_open_with_tracking_stripped_per_setting() {
        let href = "https://shop.calloway.test/a?id=7&utm_source=news&fbclid=x";
        assert_eq!(
            link_action(href, true),
            LinkAction::Open(Url::parse("https://shop.calloway.test/a?id=7").unwrap())
        );
        assert_eq!(
            link_action(href, false),
            LinkAction::Open(Url::parse(href).unwrap())
        );
    }

    #[test]
    fn mailto_composes_in_app() {
        let LinkAction::Compose(mailto) =
            link_action("mailto:ada@calloway.test?subject=Hi", true)
        else {
            panic!("expected compose");
        };
        assert_eq!(mailto.to, ["ada@calloway.test"]);
        assert_eq!(mailto.subject.as_deref(), Some("Hi"));
    }

    #[test]
    fn everything_else_is_refused() {
        for href in [
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "vbscript:x",
            "data:text/html,x",
            "file:///etc/passwd",
            "tel:+1",
            "#top",
            "/relative",
            "relative",
            "",
            "thelemail-body://message/doc",
            "about:blank",
            "blob:https://x.test/1",
            "ftp://x.test",
            "http://",
        ] {
            assert_eq!(link_action(href, true), LinkAction::Refuse, "{href}");
            assert_eq!(link_preview(href, true), None, "{href}");
        }
    }

    #[test]
    fn preview_shows_the_url_that_will_open() {
        assert_eq!(
            link_preview(" https://calloway.test/?utm_medium=x ", true).as_deref(),
            Some("https://calloway.test/")
        );
        assert_eq!(
            link_preview("mailto:ada@calloway.test", true).as_deref(),
            Some("mailto:ada@calloway.test")
        );
    }
}
