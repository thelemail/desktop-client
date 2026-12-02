use thelemail_i18n::DateStyle;
use thelemail_render::{QuoteSource, forward_quote_html, forward_quote_text};

use crate::collections::rules::js_trim;
use crate::mailbox::row::{Direction, MailRow, Recipient, RecipientKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteParts {
    pub html: String,
    pub text: String,
}

pub(crate) fn party_line<'a>(list: impl Iterator<Item = &'a Recipient>) -> String {
    list.map(|r| {
        if !r.display.is_empty() && r.display != r.address {
            format!("{} <{}>", r.display, r.address)
        } else {
            r.address.clone()
        }
    })
    .collect::<Vec<_>>()
    .join(", ")
}

pub fn forward_source(
    msg: Option<&MailRow>,
    own_name: &str,
    html: Option<String>,
    text: Option<String>,
    now_ms: i64,
) -> QuoteSource {
    let Some(msg) = msg else {
        return QuoteSource {
            epoch_ms: now_ms,
            html,
            text,
            ..QuoteSource::default()
        };
    };
    let of = |kind| {
        msg.recipients
            .iter()
            .filter(move |r: &&Recipient| r.kind == kind)
    };
    let to_line = if of(RecipientKind::To).next().is_some() {
        party_line(of(RecipientKind::To))
    } else {
        msg.to.clone()
    };
    let cc_line = of(RecipientKind::Cc)
        .next()
        .is_some()
        .then(|| party_line(of(RecipientKind::Cc)));
    QuoteSource {
        from_display: if msg.direction == Direction::Sent {
            own_name.to_owned()
        } else {
            msg.from.clone()
        },
        from_address: msg.from_addr.clone(),
        to_line,
        cc_line,
        epoch_ms: msg.epoch,
        subject: msg.subject.clone(),
        html,
        text,
    }
}

pub fn forward_quote(
    msg: Option<&MailRow>,
    own_name: &str,
    html: Option<String>,
    text: Option<String>,
    now_ms: i64,
    style: &DateStyle,
) -> QuoteParts {
    let src = forward_source(msg, own_name, html, text, now_ms);
    QuoteParts {
        html: forward_quote_html(&src, style),
        text: forward_quote_text(&src, style),
    }
}

pub fn forward_fallback_text(body: &[String], prev: &str) -> String {
    let joined = body.join("\n\n");
    js_trim(if joined.is_empty() { prev } else { &joined }).to_owned()
}

pub struct AddressedMessage<'a> {
    pub row: &'a MailRow,
    pub delivered_to: Option<&'a str>,
}

pub fn addressed_identity(
    msg: &AddressedMessage<'_>,
    thread: &[AddressedMessage<'_>],
    own_address: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let candidates = std::iter::once(msg.delivered_to)
        .chain(thread.iter().map(|t| t.delivered_to))
        .chain(std::iter::once(Some(msg.row.from_addr.as_str())))
        .chain(msg.row.recipients.iter().map(|r| Some(r.address.as_str())))
        .chain(
            thread
                .iter()
                .flat_map(|t| t.row.recipients.iter().map(|r| Some(r.address.as_str()))),
        );
    candidates
        .flatten()
        .filter(|a| !a.is_empty())
        .find_map(own_address)
}
