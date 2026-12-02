use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use thelemail_mime::{
    BASE64_WINDOW, Boundaries, CalendarPart, Disposition, IssuedHeaders, MimeArgs, MimeAttachment,
    Party, RelatedPart, base64_lines, build_body_entity, build_mime, compose_mime,
    message_id_domain, utc_date,
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/mime-build");

#[derive(Default)]
struct Counter(u64);

impl Boundaries for Counter {
    fn next_token(&mut self) -> String {
        self.0 += 1;
        format!("{:08x}000040008000{:012x}", self.0, self.0)
    }
}

#[derive(Deserialize)]
struct Bytes {
    b64: String,
}

impl Bytes {
    fn decode(&self) -> Vec<u8> {
        STANDARD.decode(&self.b64).expect("b64")
    }
}

#[derive(Deserialize)]
struct WireParty {
    display: String,
    address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRelated {
    content_id: String,
    content_type: String,
    bytes: Bytes,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireAttachment {
    filename: String,
    content_type: String,
    source: Bytes,
    disposition: Option<String>,
    content_id: Option<String>,
}

#[derive(Deserialize)]
struct WireCalendar {
    method: String,
    ics: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireArgs {
    from_name: String,
    from_address: String,
    to: Vec<WireParty>,
    #[serde(default)]
    cc: Vec<WireParty>,
    #[serde(default)]
    bcc: Vec<WireParty>,
    reply_to: Option<WireParty>,
    subject: String,
    body: String,
    body_html: Option<String>,
    date: i64,
    message_id: String,
    message_id_domain: Option<String>,
    in_reply_to: Option<String>,
    #[serde(default)]
    references: Vec<String>,
    calendar: Option<WireCalendar>,
    #[serde(default)]
    related_parts: Vec<WireRelated>,
    #[serde(default)]
    attachments: Vec<WireAttachment>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireIssued {
    date: String,
    message_id: String,
    from_name: String,
    from_address: String,
    in_reply_to: Option<String>,
    #[serde(default)]
    references: Vec<String>,
    reply_to: Option<String>,
}

#[derive(Deserialize)]
struct Case {
    args: WireArgs,
    issued: WireIssued,
}

fn party(p: WireParty) -> Party {
    Party::new(p.display, p.address)
}

fn args(w: WireArgs) -> MimeArgs {
    MimeArgs {
        from_name: w.from_name,
        from_address: w.from_address,
        to: w.to.into_iter().map(party).collect(),
        cc: w.cc.into_iter().map(party).collect(),
        bcc: w.bcc.into_iter().map(party).collect(),
        reply_to: w.reply_to.map(party),
        subject: w.subject,
        body: w.body,
        body_html: w.body_html,
        date_ms: w.date,
        message_id: w.message_id,
        message_id_domain: w.message_id_domain,
        in_reply_to: w.in_reply_to,
        references: w.references,
        calendar: w.calendar.map(|c| CalendarPart {
            method: c.method,
            ics: c.ics,
        }),
        related_parts: w
            .related_parts
            .into_iter()
            .map(|p| RelatedPart {
                content_id: p.content_id,
                content_type: p.content_type,
                bytes: p.bytes.decode(),
            })
            .collect(),
        attachments: w
            .attachments
            .into_iter()
            .map(|a| MimeAttachment {
                filename: a.filename,
                content_type: a.content_type,
                bytes: a.source.decode(),
                disposition: match a.disposition.as_deref() {
                    Some("inline") => Disposition::Inline,
                    _ => Disposition::Attachment,
                },
                content_id: a.content_id,
            })
            .collect(),
    }
}

fn issued(w: WireIssued) -> IssuedHeaders {
    IssuedHeaders {
        date: w.date,
        message_id: w.message_id,
        from_name: w.from_name,
        from_address: w.from_address,
        in_reply_to: w.in_reply_to,
        references: w.references,
        reply_to: w.reply_to,
    }
}

fn cases() -> BTreeMap<String, Case> {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/meta.json")).expect("meta");
    serde_json::from_str(&raw).expect("parse meta")
}

fn expected(name: &str, ext: &str) -> Vec<u8> {
    std::fs::read(format!("{FIXTURES}/{name}.{ext}")).unwrap_or_else(|_| panic!("{name}.{ext}"))
}

fn same(name: &str, kind: &str, got: &[u8], want: &[u8]) {
    if got != want {
        panic!(
            "{name} {kind} differs\n--- rust\n{}\n--- web\n{}",
            String::from_utf8_lossy(got),
            String::from_utf8_lossy(want)
        );
    }
}

#[test]
fn builds_the_same_message_as_the_web_client() {
    let cases = cases();
    assert!(cases.len() >= 16);
    for (name, case) in cases {
        let a = args(case.args);
        let i = issued(case.issued);
        same(
            &name,
            "message",
            &build_mime(&a, &mut Counter::default()),
            &expected(&name, "eml"),
        );
        same(
            &name,
            "entity",
            &build_body_entity(&a, &mut Counter::default()),
            &expected(&name, "entity"),
        );
        same(
            &name,
            "issued",
            &compose_mime(&a, &i, &mut Counter::default()),
            &expected(&name, "issued"),
        );
    }
}

#[test]
fn built_messages_parse_back_with_the_same_parts() {
    for name in [
        "attachments",
        "attachments-related",
        "calendar",
        "html-related",
    ] {
        let raw = expected(name, "eml");
        let parsed = thelemail_mime::extract(&raw, 1 << 20);
        assert!(!parsed.attachments.is_empty(), "{name}");
    }
}

#[test]
fn windowed_base64_matches_one_pass_lines() {
    let bytes: Vec<u8> = (0..BASE64_WINDOW + 100).map(|i| (i * 7) as u8).collect();
    let a = MimeArgs {
        from_address: "a@thelemail.test".into(),
        attachments: vec![MimeAttachment {
            filename: "big.bin".into(),
            content_type: "application/octet-stream".into(),
            bytes: bytes.clone(),
            disposition: Disposition::Attachment,
            content_id: None,
        }],
        ..MimeArgs::default()
    };
    let out = String::from_utf8(build_mime(&a, &mut Counter::default())).expect("utf8");
    assert!(out.contains(&base64_lines(&bytes)));
}

#[test]
fn message_id_domain_follows_the_sender() {
    assert_eq!(message_id_domain("ada@thelemail.test"), "thelemail.test");
    assert_eq!(message_id_domain("<ada@a@b.test>"), "b.test");
    assert_eq!(message_id_domain("nobody"), "thelemail.local");
    assert_eq!(message_id_domain("ada@"), "thelemail.local");
}

#[test]
fn dates_use_the_web_utc_format() {
    assert_eq!(utc_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(utc_date(1_796_115_907_000), "Tue, 01 Dec 2026 09:05:07 GMT");
}

#[derive(Deserialize)]
struct WireMailbox {
    name: String,
    address: String,
}

#[derive(Deserialize)]
struct AddressCase {
    input: String,
    mailbox: WireMailbox,
    split: Vec<String>,
    list: Vec<WireMailbox>,
    inside: bool,
    display: String,
}

fn mailbox(m: &WireMailbox) -> thelemail_mime::ParsedMailbox {
    thelemail_mime::ParsedMailbox {
        name: m.name.clone(),
        address: m.address.clone(),
    }
}

#[test]
fn parses_addresses_like_the_web_client() {
    let raw = std::fs::read_to_string(format!("{FIXTURES}/address.json")).expect("address");
    let cases: Vec<AddressCase> = serde_json::from_str(&raw).expect("parse");
    assert!(cases.len() > 20);
    for c in cases {
        let input = &c.input;
        assert_eq!(
            thelemail_mime::parse_mailbox(input),
            mailbox(&c.mailbox),
            "{input:?}"
        );
        assert_eq!(
            thelemail_mime::split_address_list(input),
            c.split,
            "{input:?}"
        );
        assert_eq!(
            thelemail_mime::parse_address_list(input),
            c.list.iter().map(mailbox).collect::<Vec<_>>(),
            "{input:?}"
        );
        assert_eq!(thelemail_mime::inside_mailbox(input), c.inside, "{input:?}");
        assert_eq!(
            thelemail_mime::sanitize_display_name(input),
            c.display,
            "{input:?}"
        );
    }
}
