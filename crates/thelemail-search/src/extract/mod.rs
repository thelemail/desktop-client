pub use thelemail_files::html;

use std::collections::HashSet;
use std::sync::LazyLock;

use mail_parser::{Address, MessageParser};
use regex::Regex;
use serde::{Deserialize, Serialize};
use thelemail_mime::{AttachmentPart, BodyOptions, ParsedBody, parse_body};

use crate::regions::regions;
use crate::text::trim;
use crate::types::{field, role};
use thelemail_files::js::{utf16_len, utf16_prefix};

pub mod warning {
    pub const CHARSET: i64 = 1 << 0;
    pub const REPLACEMENT: i64 = 1 << 1;
    pub const TRUNCATED: i64 = 1 << 2;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_text: usize,
    pub max_parts: usize,
    pub max_depth: usize,
    pub max_attachments: usize,
}

pub const LIMITS: Limits = Limits {
    max_text: 4 * 1024 * 1024,
    max_parts: 512,
    max_depth: 3,
    max_attachments: 256,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Complete,
    ResourceLimited,
    Malformed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedParticipant {
    pub role: i64,
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedPart {
    pub field: i64,
    pub text: String,
    pub locator: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedAttachment {
    pub attachment_id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
    pub inline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Extracted {
    pub outcome: Outcome,
    pub subject: Option<String>,
    pub participants: Vec<ExtractedParticipant>,
    pub parts: Vec<ExtractedPart>,
    pub attachments: Vec<ExtractedAttachment>,
    pub message_id: Option<String>,
    pub list_id: Option<String>,
    pub warnings: i64,
}

impl Extracted {
    fn malformed() -> Self {
        Self {
            outcome: Outcome::Malformed,
            subject: None,
            participants: Vec::new(),
            parts: Vec::new(),
            attachments: Vec::new(),
            message_id: None,
            list_id: None,
            warnings: 0,
        }
    }
}

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").unwrap());
static CHARSET: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)charset[\s\u{feff}]*=[\s\u{feff}]*"?([A-Za-z0-9_\-:.]+)"?"#).unwrap()
});
const HEAD_SCAN: usize = 256 * 1024;

const NATIVE_CHARSETS: &[&str] = &[
    "utf-8",
    "utf8",
    "us-ascii",
    "ascii",
    "iso-8859-1",
    "iso-8859-2",
    "iso-8859-3",
    "iso-8859-4",
    "iso-8859-5",
    "iso-8859-6",
    "iso-8859-7",
    "iso-8859-8",
    "iso-8859-8-i",
    "iso-8859-10",
    "iso-8859-13",
    "iso-8859-14",
    "iso-8859-15",
    "iso-8859-16",
    "windows-1250",
    "windows-1251",
    "windows-1252",
    "windows-1253",
    "windows-1254",
    "windows-1255",
    "windows-1256",
    "windows-1257",
    "windows-1258",
    "koi8-r",
    "koi8-u",
    "ibm866",
    "macintosh",
    "x-mac-cyrillic",
    "gbk",
    "gb18030",
    "big5",
    "euc-jp",
    "euc-kr",
    "iso-2022-jp",
    "shift_jis",
    "shift-jis",
    "sjis",
    "utf-16",
    "utf-16le",
    "utf-16be",
];

fn charset_decodable(label: &str) -> bool {
    let label = trim(label).to_lowercase();
    if label.is_empty() || NATIVE_CHARSETS.contains(&label.as_str()) {
        return true;
    }
    encoding_rs::Encoding::for_label(label.as_bytes())
        .is_some_and(|e| e != encoding_rs::REPLACEMENT)
}

fn unknown_charset(bytes: &[u8]) -> bool {
    let head: String = bytes[..bytes.len().min(HEAD_SCAN)]
        .iter()
        .map(|&b| b as char)
        .collect();
    CHARSET
        .captures_iter(&head)
        .any(|c| !charset_decodable(&c[1]))
}

struct Collector {
    parts: Vec<ExtractedPart>,
    warnings: i64,
    limited: bool,
    text: usize,
    limits: Limits,
}

impl Collector {
    fn new(limits: Limits) -> Self {
        Self {
            parts: Vec::new(),
            warnings: 0,
            limited: false,
            text: 0,
            limits,
        }
    }

    fn add(&mut self, field: i64, text: &str, locator: i64) {
        if self.limited || text.is_empty() {
            return;
        }
        if text.contains('\u{fffd}') {
            self.warnings |= warning::REPLACEMENT;
        }
        if self.parts.len() >= self.limits.max_parts {
            self.truncate();
            return;
        }
        let room = self.limits.max_text.saturating_sub(self.text);
        let length = utf16_len(text);
        if length > room {
            if room > 0 {
                self.parts.push(ExtractedPart {
                    field,
                    text: utf16_prefix(text, room).to_owned(),
                    locator,
                });
            }
            self.text = self.limits.max_text;
            self.truncate();
            return;
        }
        self.text += length;
        self.parts.push(ExtractedPart {
            field,
            text: text.to_owned(),
            locator,
        });
    }

    fn body(&mut self, text: &str, locator: i64) {
        for region in regions(text) {
            self.add(region.field, &region.text, locator);
        }
    }

    fn truncate(&mut self) {
        self.limited = true;
        self.warnings |= warning::TRUNCATED;
    }
}

fn words(text: &str) -> HashSet<String> {
    let lower = text.to_lowercase();
    WORD.find_iter(&lower)
        .map(|m| m.as_str().to_owned())
        .collect()
}

fn adds_words(extra: &str, base: &str) -> bool {
    let known = words(base);
    words(extra).into_iter().any(|w| !known.contains(&w))
}

struct Mailbox {
    name: String,
    address: String,
}

fn mailboxes(value: &str) -> Vec<Mailbox> {
    let raw = format!("To: {value}\r\n\r\n");
    let Some(message) = MessageParser::default().parse_headers(raw.as_bytes()) else {
        return Vec::new();
    };
    let single = |a: &mail_parser::Addr<'_>| Mailbox {
        name: a.name.as_deref().unwrap_or_default().to_owned(),
        address: a.address.as_deref().unwrap_or_default().to_owned(),
    };
    let out: Vec<Mailbox> = match message.to() {
        None => Vec::new(),
        Some(Address::List(list)) => list.iter().map(single).collect(),
        Some(Address::Group(groups)) => groups
            .iter()
            .flat_map(|g| g.addresses.iter().map(single))
            .collect(),
    };
    out.into_iter().filter(|m| !m.address.is_empty()).collect()
}

fn first_address(value: &str) -> Vec<Mailbox> {
    let raw = format!("To: {value}\r\n\r\n");
    let Some(message) = MessageParser::default().parse_headers(raw.as_bytes()) else {
        return Vec::new();
    };
    let single = |a: &mail_parser::Addr<'_>| Mailbox {
        name: a.name.as_deref().unwrap_or_default().to_owned(),
        address: a.address.as_deref().unwrap_or_default().to_owned(),
    };
    let out: Vec<Mailbox> = match message.to() {
        None => Vec::new(),
        Some(Address::List(list)) => list.first().map(single).into_iter().collect(),
        Some(Address::Group(groups)) => groups
            .first()
            .map(|g| g.addresses.iter().map(single).collect())
            .unwrap_or_default(),
    };
    out.into_iter().filter(|m| !m.address.is_empty()).collect()
}

struct Headers<'a>(&'a [(String, String)]);

impl Headers<'_> {
    fn last(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, key: &str) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(move |(k, v)| k == key && !v.is_empty())
            .map(|(_, v)| v.as_str())
    }

    fn first_in_order(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

fn participants_of(headers: &Headers<'_>) -> Vec<ExtractedParticipant> {
    let mut out = Vec::new();
    let mut push = |role: i64, list: Vec<Mailbox>| {
        out.extend(list.into_iter().map(|m| ExtractedParticipant {
            role,
            name: m.name,
            address: m.address,
        }));
    };
    push(
        role::FROM,
        headers.last("from").map(first_address).unwrap_or_default(),
    );
    push(
        role::SENDER,
        headers
            .last("sender")
            .map(first_address)
            .unwrap_or_default(),
    );
    for (key, r) in [
        ("to", role::TO),
        ("cc", role::CC),
        ("bcc", role::BCC),
        ("reply-to", role::REPLY_TO),
    ] {
        let list: Vec<Mailbox> = headers.all(key).flat_map(mailboxes).collect();
        push(r, list);
    }
    out
}

fn decoded(value: Option<&str>) -> Option<String> {
    value.map(thelemail_mime::decode_words)
}

fn options() -> BodyOptions {
    BodyOptions {
        utc_offset_seconds: 0,
        force_rfc822_attachments: true,
        collect_attachments: true,
    }
}

fn texts(parsed: &ParsedBody) -> (String, Option<String>) {
    let html = parsed.html.as_deref().map(html::html_to_text);
    let text = parsed
        .text
        .as_deref()
        .filter(|t| !trim(t).is_empty())
        .unwrap_or_default()
        .to_owned();
    (text, html)
}

fn is_message(mime: &str) -> bool {
    mime == "message/rfc822" || mime == "message/global"
}

struct Visit<'a> {
    collector: &'a mut Collector,
    locator: i64,
    attachments: Vec<ExtractedAttachment>,
    nested: Vec<Vec<u8>>,
    limits: Limits,
}

impl Visit<'_> {
    fn message(&mut self, parsed: &ParsedBody, depth: usize) {
        let own = self.locator;
        self.locator += 1;
        let (text, html) = texts(parsed);
        if depth > 0 {
            let headers = Headers(&parsed.headers);
            if let Some(subject) = decoded(headers.last("subject")) {
                self.collector.add(field::BODY, &subject, own);
            }
            let people = participants_of(&headers)
                .into_iter()
                .map(|p| {
                    if p.name.is_empty() {
                        p.address
                    } else {
                        format!("{} <{}>", p.name, p.address)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            if !people.is_empty() {
                self.collector.add(field::BODY, &people, own);
            }
        }
        if !text.is_empty() {
            self.collector.body(&text, own);
        }
        if let Some(html) = html.filter(|h| !h.is_empty())
            && (text.is_empty() || adds_words(&html, &text))
        {
            let locator = if text.is_empty() {
                own
            } else {
                self.locator += 1;
                self.locator - 1
            };
            self.collector.body(&html, locator);
        }
        for attachment in &parsed.attachments {
            self.attachment(attachment, depth);
        }
    }

    fn attachment(&mut self, a: &AttachmentPart, depth: usize) {
        let mime = if a.mime_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            a.mime_type.to_lowercase()
        };
        if depth == 0 && self.attachments.len() < self.limits.max_attachments {
            self.attachments.push(ExtractedAttachment {
                attachment_id: format!("mime:{}", self.attachments.len()),
                filename: a.filename.clone().unwrap_or_default(),
                mime: mime.clone(),
                size: a.content.len() as i64,
                inline: a.disposition.as_deref() == Some("inline") || a.related,
            });
        } else if depth == 0 {
            self.collector.limited = true;
        }
        if is_message(&mime) {
            self.nested.push(a.content.clone());
        }
    }
}

pub fn extract_mime(bytes: &[u8], limits: Limits) -> Extracted {
    let Ok(parsed) = parse_body(bytes, options()) else {
        return Extracted::malformed();
    };
    let mut collector = Collector::new(limits);
    if unknown_charset(bytes) {
        collector.warnings |= warning::CHARSET;
    }
    let mut visit = Visit {
        collector: &mut collector,
        locator: 0,
        attachments: Vec::new(),
        nested: Vec::new(),
        limits,
    };
    visit.message(&parsed, 0);
    let mut queue: std::collections::VecDeque<(Vec<u8>, usize)> =
        visit.nested.drain(..).map(|b| (b, 1)).collect();
    while let Some((bytes, depth)) = queue.pop_front() {
        if visit.collector.limited {
            break;
        }
        if depth > limits.max_depth {
            visit.collector.limited = true;
            break;
        }
        let Ok(inner) = parse_body(&bytes, options()) else {
            continue;
        };
        visit.message(&inner, depth);
        for b in visit.nested.drain(..) {
            queue.push_back((b, depth + 1));
        }
    }
    let attachments = std::mem::take(&mut visit.attachments);
    let headers = Headers(&parsed.headers);
    Extracted {
        outcome: if collector.limited {
            Outcome::ResourceLimited
        } else {
            Outcome::Complete
        },
        subject: decoded(headers.last("subject")),
        participants: participants_of(&headers),
        parts: collector.parts,
        attachments,
        message_id: decoded(headers.last("message-id")),
        list_id: headers
            .first_in_order("list-id")
            .map(|v| trim(v).to_owned())
            .filter(|v| !v.is_empty()),
        warnings: collector.warnings,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentFile {
    pub filename: String,
    pub mime: String,
    pub bytes: Vec<u8>,
}

pub fn attachment_file(mime: &[u8], attachment_id: &str) -> Option<AttachmentFile> {
    let index: usize = attachment_id.strip_prefix("mime:")?.parse().ok()?;
    let parsed = parse_body(mime, options()).ok()?;
    let part = parsed.attachments.into_iter().nth(index)?;
    Some(AttachmentFile {
        filename: part.filename.unwrap_or_default(),
        mime: if part.mime_type.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            part.mime_type.to_lowercase()
        },
        bytes: part.content,
    })
}
