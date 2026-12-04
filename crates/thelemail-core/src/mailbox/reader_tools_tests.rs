use serde::Deserialize;
use serde_json::Value;

use super::headers::split_mime_headers;
use super::report::{build_report_request, cap_header_bytes};
use super::row::Unsubscribe;
use super::unsubscribe::{MailtoTarget, UnsubscribeMethod, parse_mailto, unsubscribe_method};
use crate::api::messages::ReportKind;

#[derive(Deserialize)]
struct Cases {
    split: Vec<Split>,
    caps: Vec<Cap>,
    reports: Vec<Report>,
    mailtos: Vec<MailtoCase>,
    methods: Vec<MethodCase>,
}

#[derive(Deserialize)]
struct Split {
    mime: String,
    headers: String,
}

#[derive(Deserialize)]
struct Cap {
    block: String,
    max: usize,
    out: String,
}

#[derive(Deserialize)]
struct Report {
    kind: String,
    consent: bool,
    headers: Option<String>,
    sender: Option<String>,
    request: Value,
}

#[derive(Deserialize)]
struct Target {
    to: String,
    subject: String,
    body: String,
}

#[derive(Deserialize)]
struct MailtoCase {
    uri: String,
    target: Option<Target>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OneClick {
    url: String,
    tag: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    one_click: Option<OneClick>,
    mailto: Option<String>,
    page: Option<String>,
}

#[derive(Deserialize)]
struct MethodCase {
    links: Option<Links>,
    method: Option<Value>,
}

fn cases() -> Cases {
    serde_json::from_str(include_str!("../../../../fixtures/reader-tools/cases.json")).unwrap()
}

fn target(t: Target) -> MailtoTarget {
    MailtoTarget {
        to: t.to,
        subject: t.subject,
        body: t.body,
    }
}

#[test]
fn header_split_matches_web() {
    for case in cases().split {
        assert_eq!(
            split_mime_headers(&case.mime),
            case.headers,
            "{:?}",
            case.mime
        );
    }
}

#[test]
fn header_cap_matches_web() {
    for case in cases().caps {
        assert_eq!(
            cap_header_bytes(&case.block, case.max),
            case.out,
            "max {}",
            case.max
        );
    }
}

#[test]
fn report_request_matches_web() {
    for case in cases().reports {
        let kind = match case.kind.as_str() {
            "spam" => ReportKind::Spam,
            _ => ReportKind::Phishing,
        };
        let built = build_report_request(
            kind,
            case.consent,
            case.headers.as_deref(),
            case.sender.as_deref(),
        );
        assert_eq!(
            serde_json::to_value(&built).unwrap(),
            case.request,
            "{:?} {:?}",
            case.headers,
            case.sender
        );
    }
}

#[test]
fn mailto_parsing_matches_web() {
    for case in cases().mailtos {
        assert_eq!(
            parse_mailto(&case.uri),
            case.target.map(target),
            "{}",
            case.uri
        );
    }
}

#[test]
fn method_order_matches_web() {
    for case in cases().methods {
        let links = case.links.map(|l| Unsubscribe {
            one_click: l.one_click.map(|o| (o.url, o.tag)),
            mailto: l.mailto,
            page: l.page,
        });
        let method = links.as_ref().and_then(unsubscribe_method);
        let expected = case.method.map(|m| match m["kind"].as_str().unwrap() {
            "one-click" => UnsubscribeMethod::OneClick {
                url: m["url"].as_str().unwrap().to_owned(),
                tag: m["tag"].as_str().unwrap().to_owned(),
            },
            "mailto" => UnsubscribeMethod::Mailto(MailtoTarget {
                to: m["to"].as_str().unwrap().to_owned(),
                subject: m["subject"].as_str().unwrap().to_owned(),
                body: m["body"].as_str().unwrap().to_owned(),
            }),
            _ => UnsubscribeMethod::Page {
                url: m["url"].as_str().unwrap().to_owned(),
            },
        });
        assert_eq!(method, expected);
    }
}

fn address(
    id: &str,
    email: &str,
    primary: bool,
    suspended: bool,
) -> crate::compose::identities::AccountAddress {
    crate::compose::identities::AccountAddress {
        id: id.to_owned(),
        email: email.to_owned(),
        name: None,
        shared: false,
        is_primary: primary,
        shared_alias_id: None,
        suspended,
        ..Default::default()
    }
}

#[test]
fn unsubscribe_sends_from_the_address_the_list_wrote_to() {
    use super::unsubscribe::unsubscribe_identity;
    let addresses = [
        address("a", "ada@calloway.test", true, false),
        address("b", "lists@calloway.test", false, false),
        address("c", "old@calloway.test", false, true),
    ];
    let pick = |to: Option<&str>| {
        unsubscribe_identity(&addresses, Some("Ada"), "ada@calloway.test", to).map(|i| i.email)
    };
    assert_eq!(
        pick(Some("Lists@Calloway.test")).as_deref(),
        Some("lists@calloway.test")
    );
    assert_eq!(
        pick(Some("lists+news@calloway.test")).as_deref(),
        Some("lists@calloway.test")
    );
    assert_eq!(
        pick(Some("old@calloway.test")).as_deref(),
        Some("ada@calloway.test")
    );
    assert_eq!(
        pick(Some("stranger@elsewhere.test")).as_deref(),
        Some("ada@calloway.test")
    );
    assert_eq!(pick(None).as_deref(), Some("ada@calloway.test"));
    assert_eq!(
        unsubscribe_identity(&[], None, "ada@calloway.test", Some("x@y.test"))
            .map(|i| i.email)
            .as_deref(),
        Some("ada@calloway.test")
    );
}
