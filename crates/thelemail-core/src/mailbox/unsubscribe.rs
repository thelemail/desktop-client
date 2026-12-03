use std::sync::Arc;

use crate::Core;
use crate::api::ApiError;
use crate::api::messages;
use crate::collections::rules::{is_js_space, js_trim};
use crate::compose::identities::{
    AccountAddress, SendIdentity, address_by_email, choose_from, identity_options,
};

use super::report::utf16_prefix;
use super::row::Unsubscribe;

const DEFAULT_TEXT: &str = "unsubscribe";
const MAX_SUBJECT_UNITS: usize = 998;
const MAX_BODY_UNITS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailtoTarget {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnsubscribeMethod {
    OneClick { url: String, tag: String },
    Mailto(MailtoTarget),
    Page { url: String },
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

fn decode_component(part: &str) -> Option<String> {
    let bytes = part.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let high = hex(*bytes.get(at + 1)?)?;
            let low = hex(*bytes.get(at + 2)?)?;
            out.push(high << 4 | low);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn address_part(c: char) -> bool {
    !(is_js_space(c) || matches!(c, '@' | '<' | '>' | '(' | ')' | ',' | ';' | ':' | '"'))
}

fn is_address(candidate: &str) -> bool {
    let Some((local, domain)) = candidate.split_once('@') else {
        return false;
    };
    if local.is_empty() || !local.chars().all(address_part) || !domain.chars().all(address_part) {
        return false;
    }
    let chars: Vec<char> = domain.chars().collect();
    chars.len() >= 3 && chars[1..chars.len() - 1].contains(&'.')
}

fn single_line(subject: &str) -> String {
    let mut out = String::with_capacity(subject.len());
    let mut in_break = false;
    for c in subject.chars() {
        if c == '\r' || c == '\n' {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
        } else {
            out.push(c);
            in_break = false;
        }
    }
    out
}

fn or_default(text: &str) -> String {
    if text.is_empty() {
        DEFAULT_TEXT.to_owned()
    } else {
        text.to_owned()
    }
}

pub fn parse_mailto(uri: &str) -> Option<MailtoTarget> {
    let scheme = uri.get(..7)?;
    if !scheme.eq_ignore_ascii_case("mailto:") {
        return None;
    }
    let rest = &uri[7..];
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut recipients: Vec<String> = Vec::new();
    for raw in path.split(',') {
        if let Some(address) = decode_component(js_trim(raw))
            && !address.is_empty()
        {
            recipients.push(js_trim(&address).to_owned());
        }
    }
    let mut subject = String::new();
    let mut body = String::new();
    for field in query.split('&').filter(|f| !f.is_empty()) {
        let (name, value) = field.split_once('=').unwrap_or((field, ""));
        let value = decode_component(value)?;
        match name.to_lowercase().as_str() {
            "to" => recipients.extend(
                value
                    .split(',')
                    .map(js_trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_owned),
            ),
            "subject" => subject = value,
            "body" => body = value,
            _ => {}
        }
    }
    let to = recipients.into_iter().find(|r| is_address(r))?;
    let subject = single_line(&subject);
    let subject = utf16_prefix(js_trim(&subject), MAX_SUBJECT_UNITS);
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    let body = utf16_prefix(&body, MAX_BODY_UNITS);
    Some(MailtoTarget {
        to,
        subject: or_default(subject),
        body: or_default(body),
    })
}

pub fn unsubscribe_method(links: &Unsubscribe) -> Option<UnsubscribeMethod> {
    if let Some((url, tag)) = &links.one_click {
        return Some(UnsubscribeMethod::OneClick {
            url: url.clone(),
            tag: tag.clone(),
        });
    }
    if let Some(target) = links.mailto.as_deref().and_then(parse_mailto) {
        return Some(UnsubscribeMethod::Mailto(target));
    }
    links
        .page
        .clone()
        .map(|url| UnsubscribeMethod::Page { url })
}

pub fn unsubscribe_identity(
    addresses: &[AccountAddress],
    full_name: Option<&str>,
    account_email: &str,
    delivered_to: Option<&str>,
) -> Option<SendIdentity> {
    let own = delivered_to.and_then(|to| {
        address_by_email(addresses, to)
            .or_else(|| address_by_email(addresses, &crate::recipient::canonical(to)))
    });
    let options = identity_options(addresses, full_name, account_email);
    choose_from(&options, own.map(|a| a.email.as_str()))
        .identity
        .or_else(|| {
            (!account_email.is_empty()).then(|| SendIdentity {
                name: full_name.unwrap_or(account_email).to_owned(),
                email: account_email.to_owned(),
                kind: crate::compose::identities::IdentityKind::Default,
                address_id: String::new(),
                alias_id: None,
            })
        })
}

pub async fn one_click(
    core: &Arc<Core>,
    account_id: &str,
    message_id: &str,
    url: &str,
    tag: &str,
) -> Result<(), ApiError> {
    messages::unsubscribe(core.api(), account_id, message_id, url, tag).await
}

pub fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}
