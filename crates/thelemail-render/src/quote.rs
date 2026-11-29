use thelemail_i18n::DateStyle;
use thelemail_i18n::dates::{format_clock, format_date_long, format_weekday};

use crate::js;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuoteSource {
    pub from_display: String,
    pub from_address: String,
    pub to_line: String,
    pub cc_line: Option<String>,
    pub epoch_ms: i64,
    pub subject: String,
    pub html: Option<String>,
    pub text: Option<String>,
}

pub const FORWARD_MARKER: &str = "---------- Forwarded message ---------";

const BLOCKQUOTE_STYLE: &str = "margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex";

const FORWARD_HEADER_FIELDS: [&str; 8] = [
    "from", "date", "sent", "subject", "to", "cc", "bcc", "reply-to",
];

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

fn split_lines(s: &str) -> impl Iterator<Item = &str> {
    s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l))
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    js::starts_with_ignore_case(s, prefix).then(|| &s[prefix.len()..])
}

pub fn stripped_subject(s: &str) -> String {
    let t = js::trim(s);
    let rest = ["re:", "fwd:", "fw:"]
        .iter()
        .find_map(|p| strip_prefix_ignore_case(t, p))
        .map_or(t, |rest| rest.trim_start_matches(js::is_whitespace));
    js::trim(rest).to_owned()
}

fn party_label(src: &QuoteSource) -> String {
    match (src.from_display.is_empty(), src.from_address.is_empty()) {
        (false, false) => format!("{} <{}>", src.from_display, src.from_address),
        (_, false) => format!("<{}>", src.from_address),
        _ => src.from_display.clone(),
    }
}

fn attribution_date(epoch_ms: i64, style: &DateStyle) -> String {
    format!(
        "{}, {} at {}",
        format_weekday(epoch_ms, false, style),
        format_date_long(epoch_ms, style),
        format_clock(epoch_ms, style)
    )
}

fn source_html(src: &QuoteSource) -> String {
    match src.html.as_deref().filter(|h| !h.is_empty()) {
        Some(html) => html.to_owned(),
        None => split_lines(&escape_html(src.text.as_deref().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("<br>"),
    }
}

fn source_text(src: &QuoteSource) -> &str {
    src.text.as_deref().unwrap_or_default()
}

pub fn reply_attribution(src: &QuoteSource, style: &DateStyle) -> String {
    format!(
        "On {}, {} wrote:",
        attribution_date(src.epoch_ms, style),
        party_label(src)
    )
}

pub fn reply_quote_html(src: &QuoteSource, style: &DateStyle) -> String {
    format!(
        r#"<div class="gmail_quote"><div class="gmail_attr">{}</div><blockquote class="gmail_quote" style="{BLOCKQUOTE_STYLE}">{}</blockquote></div>"#,
        escape_html(&reply_attribution(src, style)),
        source_html(src)
    )
}

pub fn reply_quote_text(src: &QuoteSource, style: &DateStyle) -> String {
    let quoted: Vec<String> = split_lines(source_text(src))
        .map(|l| format!("> {l}"))
        .collect();
    format!("{}\n{}", reply_attribution(src, style), quoted.join("\n"))
}

fn forward_header_lines(src: &QuoteSource, style: &DateStyle) -> Vec<String> {
    let mut lines = vec![
        FORWARD_MARKER.to_owned(),
        format!("From: {}", party_label(src)),
        format!("Date: {}", attribution_date(src.epoch_ms, style)),
        format!("Subject: {}", stripped_subject(&src.subject)),
        format!("To: {}", src.to_line),
    ];
    if let Some(cc) = src.cc_line.as_deref().filter(|c| !c.is_empty()) {
        lines.push(format!("Cc: {cc}"));
    }
    lines
}

pub fn forward_quote_text(src: &QuoteSource, style: &DateStyle) -> String {
    let mut lines = forward_header_lines(src, style);
    lines.push(String::new());
    lines.push(source_text(src).to_owned());
    lines.join("\n")
}

pub fn forward_quote_html(src: &QuoteSource, style: &DateStyle) -> String {
    let head: Vec<String> = forward_header_lines(src, style)
        .iter()
        .map(|l| escape_html(l))
        .collect();
    format!(
        r#"<div class="gmail_quote"><div class="gmail_attr">{}</div><br>{}</div>"#,
        head.join("<br>"),
        source_html(src)
    )
}

fn is_forward_header_field(line: &str) -> bool {
    FORWARD_HEADER_FIELDS.iter().any(|field| {
        strip_prefix_ignore_case(line, field).is_some_and(|rest| rest.starts_with(':'))
    })
}

pub fn snippet_source(body: &str) -> String {
    let lines: Vec<&str> = split_lines(body).collect();
    let Some(marker) = lines.iter().position(|l| js::trim(l) == FORWARD_MARKER) else {
        return js::trim(body).to_owned();
    };
    let note = lines[..marker].join("\n");
    let note = js::trim(&note);
    if !note.is_empty() {
        return note.to_owned();
    }
    let mut i = marker + 1;
    while i < lines.len() && is_forward_header_field(lines[i]) {
        i += 1;
    }
    while i < lines.len() && js::trim(lines[i]).is_empty() {
        i += 1;
    }
    js::trim(&lines[i..].join("\n")).to_owned()
}
