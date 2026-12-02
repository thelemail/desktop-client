use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const BASE64_LINE_BYTES: usize = 57;
pub const BASE64_WINDOW: usize = BASE64_LINE_BYTES * 12288;
const QP_LINE_LIMIT: usize = 76;
const HEADER_LINE_LIMIT: usize = 78;
const HEADER_TOKEN_LIMIT: usize = 60;
const ENCODED_WORD_BYTES: usize = 45;
const PREAMBLE: &str = "This is a multipart message in MIME format.\r\n\r\n";
const FALLBACK_DOMAIN: &str = "thelemail.local";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Party {
    pub display: String,
    pub address: String,
}

impl Party {
    pub fn new(display: impl Into<String>, address: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            address: address.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelatedPart {
    pub content_id: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Disposition {
    #[default]
    Attachment,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    pub disposition: Disposition,
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarPart {
    pub method: String,
    pub ics: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MimeArgs {
    pub from_name: String,
    pub from_address: String,
    pub to: Vec<Party>,
    pub cc: Vec<Party>,
    pub bcc: Vec<Party>,
    pub reply_to: Option<Party>,
    pub subject: String,
    pub body: String,
    pub body_html: Option<String>,
    pub date_ms: i64,
    pub message_id: String,
    pub message_id_domain: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub calendar: Option<CalendarPart>,
    pub related_parts: Vec<RelatedPart>,
    pub attachments: Vec<MimeAttachment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssuedHeaders {
    pub date: String,
    pub message_id: String,
    pub from_name: String,
    pub from_address: String,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub reply_to: Option<String>,
}

pub trait Boundaries {
    fn next_token(&mut self) -> String;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RandomBoundaries;

impl Boundaries for RandomBoundaries {
    fn next_token(&mut self) -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }
}

pub fn build_mime(args: &MimeArgs, boundaries: &mut dyn Boundaries) -> Vec<u8> {
    message(args, None, boundaries).into_bytes()
}

pub fn build_body_entity(args: &MimeArgs, boundaries: &mut dyn Boundaries) -> Vec<u8> {
    let content = content_entity(args, boundaries);
    let mut out = content.header_lines.join("\r\n");
    out.push_str("\r\n\r\n");
    out.push_str(&content.body);
    out.into_bytes()
}

pub fn compose_mime(
    args: &MimeArgs,
    issued: &IssuedHeaders,
    boundaries: &mut dyn Boundaries,
) -> Vec<u8> {
    message(args, Some(issued), boundaries).into_bytes()
}

pub fn message_id_domain(from_address: &str) -> String {
    let clean = escape_address(from_address);
    let domain = match clean.rfind('@') {
        Some(at) => &clean[at + 1..],
        None => "",
    };
    if domain.is_empty() {
        FALLBACK_DOMAIN.to_owned()
    } else {
        domain.to_owned()
    }
}

pub fn utc_date(date_ms: i64) -> String {
    jiff::Timestamp::from_millisecond(date_ms)
        .map(|t| t.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string())
        .unwrap_or_else(|_| "Invalid Date".to_owned())
}

fn message(args: &MimeArgs, issued: Option<&IssuedHeaders>, b: &mut dyn Boundaries) -> String {
    let mut headers = header_lines(args, issued);
    let content = content_entity(args, b);
    headers.extend(content.header_lines);
    let mut out = headers.join("\r\n");
    out.push_str("\r\n\r\n");
    out.push_str(&content.body);
    out
}

fn header_lines(args: &MimeArgs, issued: Option<&IssuedHeaders>) -> Vec<String> {
    let domain = {
        let d = escape_address(args.message_id_domain.as_deref().unwrap_or(""));
        if d.is_empty() {
            FALLBACK_DOMAIN.to_owned()
        } else {
            d
        }
    };
    let from = match issued {
        Some(i) => exact_mailbox(&i.from_name, &i.from_address),
        None => mailbox(&args.from_name, &args.from_address),
    };
    let mut headers = vec![fold_header("From", &from)];
    if !args.to.is_empty() {
        headers.push(fold_header("To", &format_parties(&args.to)));
    }
    if !args.cc.is_empty() {
        headers.push(fold_header("Cc", &format_parties(&args.cc)));
    }
    if issued.is_none() && !args.bcc.is_empty() {
        headers.push(fold_header("Bcc", &format_parties(&args.bcc)));
    }
    match issued {
        Some(i) => {
            if let Some(reply_to) = i.reply_to.as_deref().filter(|r| !r.is_empty()) {
                headers.push(format!("Reply-To: {}", escape_address(reply_to)));
            }
        }
        None => {
            if let Some(reply_to) = &args.reply_to {
                headers.push(fold_header("Reply-To", &format_party(reply_to)));
            }
        }
    }
    let subject = encode_header_text(&args.subject);
    headers.push(fold_header(
        "Subject",
        if subject.is_empty() {
            "(no subject)"
        } else {
            &subject
        },
    ));
    headers.push(format!(
        "Date: {}",
        header_value(&match issued {
            Some(i) => i.date.clone(),
            None => utc_date(args.date_ms),
        })
    ));
    headers.push(format!(
        "Message-ID: {}",
        match issued {
            Some(i) => header_value(&i.message_id),
            None => ensure_angled(&format!("{}@{domain}", args.message_id)),
        }
    ));
    headers.push("MIME-Version: 1.0".to_owned());
    let in_reply_to = match issued {
        Some(i) => header_value(i.in_reply_to.as_deref().unwrap_or("")),
        None => args
            .in_reply_to
            .as_deref()
            .filter(|r| !r.is_empty())
            .map(ensure_angled)
            .unwrap_or_default(),
    };
    if !in_reply_to.is_empty() {
        headers.push(format!("In-Reply-To: {in_reply_to}"));
    }
    let references: Vec<String> = match issued {
        Some(i) => i.references.iter().map(|r| header_value(r)).collect(),
        None => args.references.iter().map(|r| ensure_angled(r)).collect(),
    };
    let refs: Vec<&str> = references
        .iter()
        .map(String::as_str)
        .filter(|r| !r.is_empty())
        .collect();
    if !refs.is_empty() {
        headers.push(fold_header("References", &refs.join(" ")));
    }
    headers
}

struct Content {
    header_lines: Vec<String>,
    body: String,
}

fn content_entity(args: &MimeArgs, b: &mut dyn Boundaries) -> Content {
    let text = normalize_crlf(&args.body);
    let html = args
        .body_html
        .as_deref()
        .filter(|h| !h.is_empty())
        .map(normalize_crlf);
    let related: Vec<&RelatedPart> = args
        .related_parts
        .iter()
        .filter(|p| !p.bytes.is_empty())
        .collect();
    let attachments: Vec<&MimeAttachment> = args
        .attachments
        .iter()
        .filter(|a| !a.bytes.is_empty())
        .collect();

    if !attachments.is_empty() || args.calendar.is_some() {
        let mut parts = vec![body_alternative(&text, html.as_deref(), &related, b)];
        for att in attachments {
            parts.push(attachment_part(att));
        }
        if let Some(cal) = &args.calendar {
            parts.push(calendar_part(cal));
        }
        let boundary = make_boundary("mix", b);
        return Content {
            header_lines: vec![format!(
                "Content-Type: multipart/mixed; boundary=\"{boundary}\""
            )],
            body: format!("{PREAMBLE}{}\r\n", multipart(&boundary, &parts)),
        };
    }
    if let Some(html) = html {
        let boundary = make_boundary("alt", b);
        let parts = vec![
            text_part(&text),
            if related.is_empty() {
                html_part(&html)
            } else {
                html_related(&html, &related, b)
            },
        ];
        return Content {
            header_lines: vec![format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\""
            )],
            body: format!("{PREAMBLE}{}\r\n", multipart(&boundary, &parts)),
        };
    }
    Content {
        header_lines: vec![
            "Content-Type: text/plain; charset=utf-8".to_owned(),
            "Content-Transfer-Encoding: quoted-printable".to_owned(),
        ],
        body: quoted_printable(&text),
    }
}

fn multipart(boundary: &str, parts: &[String]) -> String {
    let mut out = String::new();
    for p in parts {
        out.push_str("--");
        out.push_str(boundary);
        out.push_str("\r\n");
        out.push_str(p);
        out.push_str("\r\n");
    }
    out.push_str("--");
    out.push_str(boundary);
    out.push_str("--");
    out
}

fn nested(content_type: &str, boundary: &str, parts: &[String]) -> String {
    format!(
        "Content-Type: {content_type}; boundary=\"{boundary}\"\r\n\r\n{}",
        multipart(boundary, parts)
    )
}

fn body_alternative(
    text: &str,
    html: Option<&str>,
    related: &[&RelatedPart],
    b: &mut dyn Boundaries,
) -> String {
    let Some(html) = html else {
        return text_part(text);
    };
    let parts = vec![
        text_part(text),
        if related.is_empty() {
            html_part(html)
        } else {
            html_related(html, related, b)
        },
    ];
    let boundary = make_boundary("alt", b);
    nested("multipart/alternative", &boundary, &parts)
}

fn text_part(text: &str) -> String {
    format!(
        "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n{}",
        quoted_printable(text)
    )
}

fn html_part(html: &str) -> String {
    format!(
        "Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
        base64_windows(html.as_bytes())
    )
}

fn html_related(html: &str, parts: &[&RelatedPart], b: &mut dyn Boundaries) -> String {
    let boundary = make_boundary("rel", b);
    let mut all = vec![html_part(html)];
    all.extend(parts.iter().map(|p| inline_image_part(p)));
    nested("multipart/related; type=\"text/html\"", &boundary, &all)
}

fn inline_image_part(part: &RelatedPart) -> String {
    format!(
        "Content-Type: {}\r\nContent-Transfer-Encoding: base64\r\nContent-ID: {}\r\nContent-Disposition: inline\r\n\r\n{}",
        escape_content_type(&part.content_type),
        ensure_angled(&part.content_id),
        base64_windows(&part.bytes)
    )
}

fn attachment_part(att: &MimeAttachment) -> String {
    let param = header_param(&att.filename);
    let name = if param.is_empty() {
        "attachment"
    } else {
        &param
    };
    let disposition = match att.disposition {
        Disposition::Inline => "inline",
        Disposition::Attachment => "attachment",
    };
    let cid = att
        .content_id
        .as_deref()
        .map(ensure_angled)
        .filter(|c| !c.is_empty())
        .map(|c| format!("Content-ID: {c}\r\n"))
        .unwrap_or_default();
    format!(
        "{}\r\nContent-Transfer-Encoding: base64\r\n{cid}{}\r\n\r\n{}",
        fold_header(
            "Content-Type",
            &format!(
                "{}; name=\"{name}\"",
                escape_content_type(&att.content_type)
            )
        ),
        fold_header(
            "Content-Disposition",
            &format!("{disposition}; filename=\"{name}\"")
        ),
        base64_windows(&att.bytes)
    )
}

fn calendar_part(cal: &CalendarPart) -> String {
    let method: String = cal
        .method
        .to_uppercase()
        .chars()
        .filter(|c| c.is_ascii_uppercase())
        .collect();
    let method = if method.is_empty() {
        "REQUEST".to_owned()
    } else {
        method
    };
    format!(
        "Content-Type: text/calendar; method={method}; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"invite.ics\"\r\n\r\n{}",
        base64_windows(normalize_crlf(&cal.ics).as_bytes())
    )
}

fn make_boundary(tag: &str, b: &mut dyn Boundaries) -> String {
    format!("=_tm_{tag}_{}", b.next_token())
}

pub fn base64_lines(bytes: &[u8]) -> String {
    let b64 = STANDARD.encode(bytes);
    let mut out = String::with_capacity(b64.len() + b64.len() / 76 * 2);
    for (i, line) in b64.as_bytes().chunks(76).enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        out.push_str(std::str::from_utf8(line).unwrap_or_default());
    }
    out
}

fn base64_windows(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, window) in bytes.chunks(BASE64_WINDOW).enumerate() {
        if i > 0 {
            out.push_str("\r\n");
        }
        out.push_str(&base64_lines(window));
    }
    out
}

pub fn quoted_printable(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.split("\r\n") {
        let bytes = line.as_bytes();
        let mut current = String::new();
        for (i, &b) in bytes.iter().enumerate() {
            let last = i == bytes.len() - 1;
            let token =
                if ((33..=126).contains(&b) && b != b'=') || ((b == b' ' || b == b'\t') && !last) {
                    (b as char).to_string()
                } else {
                    format!("={b:02X}")
                };
            if current.len() + token.len() > QP_LINE_LIMIT - 1 {
                current.push('=');
                out.push(std::mem::take(&mut current));
            }
            current.push_str(&token);
        }
        out.push(current);
    }
    out.join("\r\n")
}

pub fn normalize_crlf(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    out
}

fn is_header_control(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1f}' | '\u{7f}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn header_value(s: &str) -> String {
    s.chars().filter(|&c| !is_header_control(c)).collect()
}

fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn js_slice(s: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut units = 0;
    for c in s.chars() {
        let len = c.len_utf16();
        if units + len > max_units {
            if units < max_units {
                out.push('\u{fffd}');
            }
            break;
        }
        units += len;
        out.push(c);
    }
    out
}

fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

fn is_plain_header_text(s: &str) -> bool {
    if s.chars().any(|c| !(' '..='~').contains(&c)) {
        return false;
    }
    !s.split(' ').any(|t| t.len() > HEADER_TOKEN_LIMIT)
}

fn encoded_word(bytes: &[u8]) -> String {
    format!("=?utf-8?B?{}?=", STANDARD.encode(bytes))
}

pub fn encode_header_text(s: &str) -> String {
    let value = header_value(s);
    if is_plain_header_text(&value) {
        value
    } else {
        encode_words(&value)
    }
}

fn encode_words(value: &str) -> String {
    let mut words = Vec::new();
    let mut chunk: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4];
    for c in value.chars() {
        let bytes = c.encode_utf8(&mut buf).as_bytes();
        if !chunk.is_empty() && chunk.len() + bytes.len() > ENCODED_WORD_BYTES {
            words.push(encoded_word(&chunk));
            chunk.clear();
        }
        chunk.extend_from_slice(bytes);
    }
    if !chunk.is_empty() {
        words.push(encoded_word(&chunk));
    }
    words.join(" ")
}

pub fn fold_header(name: &str, value: &str) -> String {
    if value.is_empty() {
        return format!("{name}:");
    }
    let mut lines = Vec::new();
    let mut line = format!("{name}:");
    let mut empty = true;
    for word in value.split(' ') {
        if !empty && utf16_len(&line) + 1 + utf16_len(word) > HEADER_LINE_LIMIT {
            lines.push(std::mem::replace(&mut line, format!(" {word}")));
        } else {
            line.push(' ');
            line.push_str(word);
            empty = false;
        }
    }
    lines.push(line);
    lines.join("\r\n")
}

fn header_text(s: &str) -> String {
    let v: String = header_value(s).chars().filter(|&c| c != '"').collect();
    js_slice(&v, 200)
}

fn quoted_text(s: &str) -> String {
    s.replace('\\', "\\\\")
}

fn mailbox(display: &str, address: &str) -> String {
    let addr = escape_address(address);
    let name = header_text(display);
    if name.is_empty() {
        return addr;
    }
    if is_plain_header_text(&name) {
        format!("\"{}\" <{addr}>", quoted_text(&name))
    } else {
        format!("{} <{addr}>", encode_header_text(&name))
    }
}

fn exact_mailbox(display: &str, address: &str) -> String {
    let addr = escape_address(address);
    let name = header_value(display);
    if name.is_empty() {
        return addr;
    }
    if is_plain_header_text(&name) && !name.contains(['"', '\\']) && name.trim() == name {
        return format!("\"{name}\" <{addr}>");
    }
    format!("{} <{addr}>", encode_words(&name))
}

fn header_param(s: &str) -> String {
    let value = header_text(s);
    if is_plain_header_text(&value) {
        quoted_text(&value)
    } else {
        encode_header_text(&value)
    }
}

fn format_party(p: &Party) -> String {
    mailbox(&p.display, &p.address)
}

fn format_parties(parties: &[Party]) -> String {
    parties
        .iter()
        .map(format_party)
        .collect::<Vec<_>>()
        .join(", ")
}

fn ensure_angled(id: &str) -> String {
    let s: String = header_value(id)
        .chars()
        .filter(|&c| c != '<' && c != '>' && !js_space(c))
        .collect();
    if s.is_empty() { s } else { format!("<{s}>") }
}

fn escape_address(s: &str) -> String {
    let v: String = header_value(s)
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                '<' | '>' | ',' | ';' | ':' | '"' | '\\' | '(' | ')' | '[' | ']'
            ) && !js_space(c)
        })
        .collect();
    js_slice(&v, 320)
}

fn escape_content_type(s: &str) -> String {
    let v: String = header_value(s)
        .chars()
        .filter(|&c| {
            !matches!(
                c,
                ';' | '"' | '\\' | '(' | ')' | '<' | '>' | ',' | ':' | '[' | ']' | '?' | '='
            ) && !js_space(c)
        })
        .collect();
    let t = js_slice(&v, 200);
    if t.is_empty() {
        "application/octet-stream".to_owned()
    } else {
        t
    }
}
