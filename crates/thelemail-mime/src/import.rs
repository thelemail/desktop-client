use std::collections::HashSet;

use mail_parser::{Address, HeaderValue, MessageParser, MimeHeaders, PartType};

use crate::build::Party;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportDisposition {
    Attachment,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportAttachment {
    pub filename: String,
    pub mime_type: String,
    pub disposition: ImportDisposition,
    pub content_id: Option<String>,
    pub bytes: Vec<u8>,
}

impl ImportAttachment {
    pub fn is_inline(&self) -> bool {
        self.disposition == ImportDisposition::Inline
    }

    pub fn goes_in_body(&self) -> bool {
        self.is_inline() && self.content_id.is_some()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportedEml {
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub date_ms: Option<i64>,
    pub subject: String,
    pub from: Party,
    pub to: Vec<Party>,
    pub cc: Vec<Party>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<ImportAttachment>,
}

fn angled(id: &str) -> String {
    format!("<{id}>")
}

fn ids(value: &HeaderValue<'_>) -> Vec<String> {
    match value {
        HeaderValue::Text(id) => vec![angled(id)],
        HeaderValue::TextList(list) => list.iter().map(|id| angled(id)).collect(),
        _ => Vec::new(),
    }
}

fn parties(address: Option<&Address<'_>>) -> Vec<Party> {
    address
        .map(|a| {
            a.iter()
                .filter_map(|addr| {
                    let address = addr.address.as_deref().filter(|a| !a.is_empty())?;
                    Some(Party {
                        display: addr.name.as_deref().unwrap_or_default().to_owned(),
                        address: address.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn joined<'a>(parts: impl Iterator<Item = &'a str>) -> Option<String> {
    let all: Vec<&str> = parts.filter(|p| !p.is_empty()).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

fn strip_cid(cid: &str) -> String {
    let cid = cid.strip_prefix('<').unwrap_or(cid);
    cid.strip_suffix('>').unwrap_or(cid).to_owned()
}

fn remote_sources(html: &str) -> Vec<(usize, usize)> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find("<img") {
        let start = at + found;
        let after = lower.as_bytes().get(start + 4).copied();
        at = start + 4;
        if after.is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        if let Some((from, to)) = img_src(&lower[start..end]) {
            out.push((start + from, start + to));
        }
        at = end;
    }
    out
}

fn img_src(lower: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(found) = lower[from..].find("src") {
        let pos = from + found;
        from = pos + 3;
        let before = lower.as_bytes().get(pos.wrapping_sub(1)).copied();
        if pos == 0 || !before.is_some_and(|b| b.is_ascii_whitespace()) {
            continue;
        }
        let rest = lower[pos + 3..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let quoted = rest.starts_with('"') || rest.starts_with('\'');
        let value_at = lower.len() - rest.len() + usize::from(quoted);
        let value = &lower[value_at..];
        let end = value
            .find(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '>')
            .unwrap_or(value.len());
        let url = &value[..end];
        return (url.starts_with("http://") || url.starts_with("https://"))
            .then_some((value_at, value_at + end));
    }
    None
}

pub fn remote_image_urls(html: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    remote_sources(html)
        .into_iter()
        .map(|(from, to)| html[from..to].to_owned())
        .filter(|url| seen.insert(url.clone()))
        .collect()
}

pub fn replace_image_sources(html: &str, replace: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut last = 0;
    for (from, to) in remote_sources(html) {
        if let Some(next) = replace(&html[from..to]) {
            out.push_str(&html[last..from]);
            out.push_str(&next);
            last = to;
        }
    }
    out.push_str(&html[last..]);
    out
}

pub fn parse_import(raw: &[u8]) -> Option<ImportedEml> {
    let message = MessageParser::default().parse(raw)?;
    let mut related = HashSet::new();
    for part in &message.parts {
        let is_related = part.content_type().is_some_and(|ct| {
            ct.ctype().eq_ignore_ascii_case("multipart")
                && ct
                    .subtype()
                    .is_some_and(|s| s.eq_ignore_ascii_case("related"))
        });
        if let (true, Some(children)) = (is_related, part.sub_parts()) {
            related.extend(children.iter().copied());
        }
    }
    let text = joined(message.text_bodies().filter_map(|p| match &p.body {
        PartType::Text(t) => Some(t.as_ref()),
        _ => None,
    }));
    let html = joined(message.html_bodies().filter_map(|p| match &p.body {
        PartType::Html(h) => Some(h.as_ref()),
        _ => None,
    }));
    let mut attachments = Vec::new();
    for &id in &message.attachments {
        let Some(part) = message.parts.get(id as usize) else {
            continue;
        };
        let bytes = part.contents();
        if bytes.is_empty() {
            continue;
        }
        let inline = related.contains(&id)
            || part
                .content_disposition()
                .is_some_and(|d| d.ctype().eq_ignore_ascii_case("inline"));
        let content_id = part.content_id().map(strip_cid).filter(|c| !c.is_empty());
        let filename = match (
            part.attachment_name().filter(|n| !n.is_empty()),
            &content_id,
        ) {
            (Some(name), _) => name.to_owned(),
            (None, Some(cid)) if inline => cid.clone(),
            _ => format!("attachment-{}", attachments.len()),
        };
        let mime_type = part
            .content_type()
            .map(|ct| match ct.subtype() {
                Some(sub) => format!("{}/{}", ct.ctype(), sub),
                None => ct.ctype().to_owned(),
            })
            .unwrap_or_else(|| "application/octet-stream".to_owned());
        attachments.push(ImportAttachment {
            filename,
            mime_type,
            disposition: if inline {
                ImportDisposition::Inline
            } else {
                ImportDisposition::Attachment
            },
            content_id,
            bytes: bytes.to_vec(),
        });
    }
    let date_ms = message
        .date()
        .filter(|d| d.is_valid())
        .map(|d| d.to_timestamp() * 1000);
    Some(ImportedEml {
        message_id: message.message_id().filter(|id| !id.is_empty()).map(angled),
        in_reply_to: ids(message.in_reply_to()).into_iter().next(),
        references: ids(message.references()),
        date_ms,
        subject: message.subject().unwrap_or_default().to_owned(),
        from: parties(message.from())
            .into_iter()
            .next()
            .unwrap_or_default(),
        to: parties(message.to()),
        cc: parties(message.cc()),
        text,
        html,
        attachments,
    })
}

#[cfg(test)]
mod tests;
