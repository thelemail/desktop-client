use thelemail_i18n::DateStyle;
use thelemail_mime::Party;
use thelemail_render::{QuoteSource, reply_quote_html, reply_quote_text};

use super::forward::{QuoteParts, party_line};
use super::reply_recipients::{ReplyMode, ReplySeed};
use crate::collections::rules::js_trim;
use crate::mailbox::query::SystemFolder;
use crate::mailbox::row::{Direction, MailRow, RecipientKind};
use crate::mailbox::thread::ThreadEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyOrigin {
    pub source_id: String,
    pub seed_id: String,
    pub seed: ReplySeed,
    pub epoch_ms: i64,
    pub to_line: String,
    pub subject: String,
    pub delivered_to: Option<String>,
    pub external_message_id: Option<String>,
}

pub fn reply_origin(message: &MailRow, last: Option<&ThreadEntry>, own_name: &str) -> ReplyOrigin {
    let seed_row = last.map_or(message, |e| &e.row);
    let sender_is_me = match last {
        Some(entry) => entry.me,
        None => message.direction == Direction::Sent,
    };
    let display = match last {
        Some(entry) if entry.me => own_name.to_owned(),
        _ => seed_row.from.clone(),
    };
    let reply_to = if seed_row.folder.is(SystemFolder::Spam) {
        Vec::new()
    } else {
        seed_row.reply_to.clone().unwrap_or_default()
    };
    ReplyOrigin {
        source_id: message.id.clone(),
        seed_id: seed_row.id.clone(),
        seed: ReplySeed {
            sender: Party::new(display, seed_row.from_addr.clone()),
            sender_is_me,
            recipients: seed_row.recipients.clone(),
            reply_to,
        },
        epoch_ms: seed_row.epoch,
        to_line: seed_row.to.clone(),
        subject: message.subject.clone(),
        delivered_to: last.and_then(|e| e.delivered_to.clone()),
        external_message_id: last.and_then(|e| e.external_message_id.clone()),
    }
}

pub fn reply_source(
    origin: &ReplyOrigin,
    html: Option<String>,
    text: Option<String>,
) -> QuoteSource {
    let of = |kind| {
        origin
            .seed
            .recipients
            .iter()
            .filter(move |r| r.kind == kind)
    };
    QuoteSource {
        from_display: origin.seed.sender.display.clone(),
        from_address: origin.seed.sender.address.clone(),
        to_line: if of(RecipientKind::To).next().is_some() {
            party_line(of(RecipientKind::To))
        } else {
            origin.to_line.clone()
        },
        cc_line: of(RecipientKind::Cc)
            .next()
            .is_some()
            .then(|| party_line(of(RecipientKind::Cc))),
        epoch_ms: origin.epoch_ms,
        subject: origin.subject.clone(),
        html,
        text,
    }
}

pub fn reply_quote(
    origin: &ReplyOrigin,
    html: Option<String>,
    text: Option<String>,
    style: &DateStyle,
) -> QuoteParts {
    let src = reply_source(origin, html, text);
    QuoteParts {
        html: reply_quote_html(&src, style),
        text: reply_quote_text(&src, style),
    }
}

pub fn reply_fallback_text(candidates: &[&str]) -> String {
    candidates
        .iter()
        .map(|c| js_trim(c))
        .find(|c| !c.is_empty())
        .unwrap_or_default()
        .to_owned()
}

pub fn mode_name(mode: ReplyMode) -> &'static str {
    match mode {
        ReplyMode::Reply => "reply",
        ReplyMode::All => "all",
    }
}

pub fn parse_mode(raw: &str) -> Option<ReplyMode> {
    match raw {
        "reply" => Some(ReplyMode::Reply),
        "all" => Some(ReplyMode::All),
        _ => None,
    }
}

pub const FORWARD_MODE: &str = "forward";

#[cfg(test)]
mod tests;
