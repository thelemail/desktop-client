use thelemail_keystore::Keystore;

use super::doc::DraftDoc;
use crate::api::drafts::DraftListItem;
use crate::api::scheduled::{ScheduledKind, ScheduledSend, ScheduledStatus};
use crate::mailbox::row::{Preview, ReplyRef, decrypt};

const SNIPPET_CHARS: usize = 280;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRow {
    pub id: String,
    pub updated_at: String,
    pub epoch_ms: i64,
    pub subject: String,
    pub snippet: String,
    pub to: String,
    pub attachment_count: u32,
    pub unreadable: bool,
    pub local: bool,
    pub reply: Option<ReplyRef>,
}

impl DraftRow {
    pub fn replies_to(&self, message_id: &str, forward: bool) -> bool {
        self.reply
            .as_ref()
            .is_some_and(|r| r.source == message_id && (r.mode == "forward") == forward)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledRow {
    pub id: String,
    pub kind: ScheduledKind,
    pub status: ScheduledStatus,
    pub scheduled_at: String,
    pub epoch_ms: i64,
    pub subject: String,
    pub snippet: String,
    pub to: String,
    pub unreadable: bool,
}

pub fn recipient_summary<'a>(displays: impl IntoIterator<Item = &'a str>) -> String {
    let cleaned: Vec<&str> = displays
        .into_iter()
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .collect();
    if cleaned.len() <= 2 {
        return cleaned.join(", ");
    }
    format!("{} +{}", cleaned[..2].join(", "), cleaned.len() - 2)
}

fn epoch_ms(iso: &str) -> i64 {
    iso.parse::<jiff::Timestamp>()
        .map_or(0, |t| t.as_millisecond())
}

fn preview_to(preview: &Preview) -> String {
    recipient_summary(preview.recipients.iter().map(|r| {
        if r.display.trim().is_empty() {
            r.address.as_str()
        } else {
            r.display.as_str()
        }
    }))
}

pub fn draft_row(ks: &Keystore, account_id: &str, item: &DraftListItem) -> DraftRow {
    let base = DraftRow {
        id: item.id.clone(),
        updated_at: item.updated_at.clone(),
        epoch_ms: epoch_ms(&item.updated_at),
        subject: String::new(),
        snippet: String::new(),
        to: String::new(),
        attachment_count: item.attachment_count,
        unreadable: true,
        local: false,
        reply: None,
    };
    match decrypt(ks, account_id, Some(&item.encrypted_preview)) {
        Ok(preview) => DraftRow {
            to: preview_to(&preview),
            reply: preview.flags.reply.clone(),
            subject: preview.subject,
            snippet: preview.snippet,
            unreadable: false,
            ..base
        },
        Err(_) => base,
    }
}

pub fn draft_row_from_doc(id: &str, doc: &DraftDoc, now_ms: i64, local: bool) -> DraftRow {
    let to = recipient_summary(doc.to.iter().chain(&doc.cc).chain(&doc.bcc).map(|r| {
        r.name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(&r.address)
    }));
    DraftRow {
        id: id.to_owned(),
        updated_at: crate::send::preview::iso_millis(now_ms),
        epoch_ms: now_ms,
        subject: doc.subject.trim().to_owned(),
        snippet: doc.body_text.chars().take(SNIPPET_CHARS).collect(),
        to,
        attachment_count: doc.attachments.len() as u32,
        unreadable: false,
        local,
        reply: doc.reply.as_ref().map(|r| ReplyRef {
            source: r.source.clone(),
            mode: r.mode.clone(),
        }),
    }
}

pub fn scheduled_row(ks: &Keystore, account_id: &str, item: &ScheduledSend) -> ScheduledRow {
    let base = ScheduledRow {
        id: item.id.clone(),
        kind: item.kind.clone(),
        status: item.status.clone(),
        scheduled_at: item.scheduled_at.clone(),
        epoch_ms: epoch_ms(&item.scheduled_at),
        subject: String::new(),
        snippet: String::new(),
        to: String::new(),
        unreadable: true,
    };
    match decrypt(ks, account_id, item.encrypted_preview.as_deref()) {
        Ok(preview) => ScheduledRow {
            to: preview_to(&preview),
            subject: preview.subject,
            snippet: preview.snippet,
            unreadable: false,
            ..base
        },
        Err(_) => base,
    }
}

pub fn matches(query: &str, fields: &[&str]) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty() || fields.iter().any(|f| f.to_lowercase().contains(&q))
}

#[cfg(test)]
mod tests;
