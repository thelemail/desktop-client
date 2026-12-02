use std::collections::BTreeMap;

use serde::Deserialize;
use thelemail_keystore::Keystore;
use thelemail_store::view::ViewRow;

use super::query::{MailFolder, SystemFolder};
use crate::api::messages::{MessageListItem, MessageState, ThreadListItem};

pub const MAX_REPLY_TO: usize = 10;
const MAX_UNSUBSCRIBE_URI: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Received,
    Sent,
}

impl Direction {
    pub fn parse(raw: &str) -> Self {
        if raw == "sent" {
            Self::Sent
        } else {
            Self::Received
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientKind {
    To,
    Cc,
    Bcc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    pub display: String,
    pub address: String,
    pub kind: RecipientKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Party {
    pub display: String,
    pub address: String,
    pub offsite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Unsubscribe {
    pub one_click: Option<(String, String)>,
    pub mailto: Option<String>,
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentBy {
    pub alias_id: String,
    pub account_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sealed {
    Open,
    Failed { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailRow {
    pub id: String,
    pub direction: Direction,
    pub folder: MailFolder,
    pub folder_id: Option<String>,
    pub returns_to_archive: bool,
    pub from: String,
    pub from_addr: String,
    pub sender_mismatch: bool,
    pub bimi_domain: Option<String>,
    pub unsubscribe: Option<Unsubscribe>,
    pub calendar_method: Option<String>,
    pub to: String,
    pub recipients: Vec<Recipient>,
    pub reply_to: Option<Vec<Party>>,
    pub epoch: i64,
    pub subject: String,
    pub snippet: String,
    pub labels: Vec<String>,
    pub label_counts: Option<BTreeMap<String, u64>>,
    pub unread: bool,
    pub starred: bool,
    pub snoozed_until: Option<String>,
    pub thread_count: Option<u64>,
    pub thread_root_id: Option<String>,
    pub attachment_count: u64,
    pub sent_by: Option<SentBy>,
    pub trust_tier: Option<String>,
    pub sealed: Sealed,
}

impl MailRow {
    pub fn key(&self, threaded: bool) -> &str {
        if threaded {
            self.thread_root_id.as_deref().unwrap_or(&self.id)
        } else {
            &self.id
        }
    }

    pub fn thread_key(&self) -> &str {
        self.thread_root_id.as_deref().unwrap_or(&self.id)
    }

    pub fn is_fallback(&self) -> bool {
        matches!(self.sealed, Sealed::Failed { .. })
    }

    pub fn waits_for_key(&self) -> bool {
        matches!(&self.sealed, Sealed::Failed { code } if !matches!(code.as_str(), "missing_preview" | "invalid_ciphertext" | "invalid_preview"))
    }

    pub fn is_locked(&self) -> bool {
        matches!(&self.sealed, Sealed::Failed { code } if code == "locked")
    }

    pub fn apply(&mut self, patch: &Patch) {
        if let Some(folder) = &patch.folder {
            self.folder = folder.clone();
        }
        if let Some(folder_id) = &patch.folder_id {
            self.folder_id = folder_id.clone();
        }
        if let Some(v) = patch.returns_to_archive {
            self.returns_to_archive = v;
        }
        if let Some(v) = patch.unread {
            self.unread = v;
        }
        if let Some(v) = patch.starred {
            self.starred = v;
        }
        if let Some(v) = &patch.snoozed_until {
            self.snoozed_until = v.clone();
        }
        if let Some(v) = &patch.labels {
            self.labels = v.clone();
        }
        if let Some(v) = &patch.label_counts {
            self.label_counts = v.clone();
        }
    }

    pub fn snapshot(&self, patch: &Patch) -> Patch {
        Patch {
            folder: patch.folder.as_ref().map(|_| self.folder.clone()),
            folder_id: patch.folder_id.as_ref().map(|_| self.folder_id.clone()),
            returns_to_archive: patch.returns_to_archive.map(|_| self.returns_to_archive),
            unread: patch.unread.map(|_| self.unread),
            starred: patch.starred.map(|_| self.starred),
            snoozed_until: patch
                .snoozed_until
                .as_ref()
                .map(|_| self.snoozed_until.clone()),
            labels: patch.labels.as_ref().map(|_| self.labels.clone()),
            label_counts: patch
                .label_counts
                .as_ref()
                .map(|_| self.label_counts.clone()),
        }
    }

    pub fn returned_from_snooze(&self, now_ms: i64) -> bool {
        let Some(until) = &self.snoozed_until else {
            return false;
        };
        self.unread
            && self.folder.is(SystemFolder::Inbox)
            && parse_epoch(until).is_some_and(|t| t <= now_ms)
    }

    fn base(item: &MessageListItem, sealed: Sealed) -> Self {
        let direction = Direction::parse(&item.direction);
        Self {
            id: item.id.clone(),
            direction,
            folder: MailFolder::from_server(
                &item.mailbox_state,
                direction,
                item.folder_id.as_deref(),
            ),
            folder_id: item.folder_id.clone(),
            returns_to_archive: item.returns_to_archive,
            from: String::new(),
            from_addr: String::new(),
            sender_mismatch: false,
            bimi_domain: None,
            unsubscribe: None,
            calendar_method: None,
            to: String::new(),
            recipients: Vec::new(),
            reply_to: None,
            epoch: parse_epoch(&item.stored_at).unwrap_or(0),
            subject: String::new(),
            snippet: String::new(),
            labels: item.label_ids.clone(),
            label_counts: None,
            unread: !item.read,
            starred: item.starred,
            snoozed_until: item.snoozed_until.clone(),
            thread_count: None,
            thread_root_id: None,
            attachment_count: 0,
            sent_by: None,
            trust_tier: None,
            sealed,
        }
    }

    pub fn fallback(item: &MessageListItem, code: &str) -> Self {
        Self::base(
            item,
            Sealed::Failed {
                code: code.to_owned(),
            },
        )
    }

    pub fn from_item(item: &MessageListItem, preview: &Preview) -> Self {
        let mut row = Self::base(item, Sealed::Open);
        let attested = item.attested_sender.as_ref().map(|a| a.address.as_str());
        let forged = crate::sender::attested_mismatch(attested, &preview.sender.address);
        row.from_addr = forged
            .map(str::to_owned)
            .unwrap_or_else(|| preview.sender.address.clone());
        row.from = match forged {
            Some(a) => a.to_owned(),
            None if !preview.sender.display.is_empty() => preview.sender.display.clone(),
            None => preview.sender.address.clone(),
        };
        row.sender_mismatch = forged.is_some();
        row.bimi_domain = if forged.is_some() {
            None
        } else {
            crate::sender::bimi_domain(preview.flags.bimi_domain.as_deref())
        };
        row.unsubscribe = (row.direction == Direction::Received)
            .then(|| unsubscribe(&preview.flags.unsubscribe))
            .flatten();
        row.calendar_method = preview.flags.calendar.clone();
        let to: Vec<&str> = preview
            .recipients
            .iter()
            .filter(|r| r.kind == "to")
            .map(|r| r.address.as_str())
            .collect();
        row.to = if to.is_empty() {
            preview
                .recipients
                .first()
                .map(|r| r.address.clone())
                .unwrap_or_default()
        } else {
            to.join(", ")
        };
        row.recipients = preview
            .recipients
            .iter()
            .map(|r| Recipient {
                display: r.display.clone(),
                address: r.address.clone(),
                kind: match r.kind.as_str() {
                    "cc" => RecipientKind::Cc,
                    "bcc" => RecipientKind::Bcc,
                    _ => RecipientKind::To,
                },
            })
            .collect();
        row.reply_to = (item.source == "inbound_external"
            && row.direction == Direction::Received
            && forged.is_none()
            && !preview.flags.imported)
            .then(|| reply_to_parties(&preview.reply_to))
            .flatten();
        row.subject = subject(&preview.subject);
        row.snippet = preview.snippet.clone();
        row.thread_count = item.thread_count.filter(|n| *n > 1).map(|n| n as u64);
        row.thread_root_id = item.thread_root_id.clone();
        row.attachment_count = item.attachment_count.max(0) as u64;
        row.sent_by = match (&item.sent_via_alias_id, &item.sent_by_account_id) {
            (Some(alias_id), Some(account_id))
                if !alias_id.is_empty() && !account_id.is_empty() =>
            {
                Some(SentBy {
                    alias_id: alias_id.clone(),
                    account_id: account_id.clone(),
                })
            }
            _ => None,
        };
        row
    }

    pub fn with_thread(mut self, thread: &ThreadListItem) -> Self {
        self.unread = thread.unread_count > 0 || !thread.latest.read;
        self.starred = self.starred || thread.starred;
        self.thread_count = (thread.message_count > 1).then_some(thread.message_count);
        self.thread_root_id = Some(thread.thread_key.clone());
        self.label_counts = (thread.message_count > 1).then(|| thread.label_counts.clone());
        if self.attachment_count == 0 && thread.has_attachments {
            self.attachment_count = 1;
        }
        self
    }

    pub fn from_mirror(view: ViewRow) -> Self {
        let row = view.row;
        let direction = Direction::parse(&row.direction);
        let attested = row.attested_sender_address.as_deref();
        let forged = crate::sender::attested_mismatch(attested, &row.sender_address);
        let recipients: Vec<String> =
            serde_json::from_str(&row.recipients_json).unwrap_or_default();
        let mut out = Self {
            id: row.id.clone(),
            direction,
            folder: MailFolder::from_server(
                &row.mailbox_state,
                direction,
                row.folder_id.as_deref(),
            ),
            folder_id: row.folder_id.clone(),
            returns_to_archive: row.returns_to_archive,
            from: match forged {
                Some(a) => a.to_owned(),
                None if !row.sender_display.is_empty() => row.sender_display.clone(),
                None => row.sender_address.clone(),
            },
            from_addr: forged
                .map(str::to_owned)
                .unwrap_or_else(|| row.sender_address.clone()),
            sender_mismatch: forged.is_some(),
            bimi_domain: (!row.bimi_domain.is_empty() && forged.is_none())
                .then(|| row.bimi_domain.clone()),
            unsubscribe: None,
            calendar_method: None,
            to: recipients.join(", "),
            recipients: Vec::new(),
            reply_to: None,
            epoch: parse_epoch(&row.stored_at).unwrap_or(0),
            subject: subject(&row.subject),
            snippet: row.snippet.clone(),
            labels: serde_json::from_str(&row.labels_json).unwrap_or_default(),
            label_counts: None,
            unread: !row.read,
            starred: row.starred,
            snoozed_until: view.snoozed_until,
            thread_count: None,
            thread_root_id: row.thread_root_id.clone(),
            attachment_count: row.attachment_count.max(0) as u64,
            sent_by: None,
            trust_tier: row.trust_tier.clone(),
            sealed: Sealed::Open,
        };
        if let Some(thread) = view.thread {
            out.unread = thread.unread_count > 0 || !row.read;
            out.starred = out.starred || thread.starred;
            out.thread_count = (thread.message_count > 1).then_some(thread.message_count);
            out.thread_root_id = Some(thread.key);
            out.label_counts = (thread.message_count > 1).then_some(thread.label_counts);
            if out.attachment_count == 0 && thread.has_attachments {
                out.attachment_count = 1;
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Patch {
    pub folder: Option<MailFolder>,
    pub folder_id: Option<Option<String>>,
    pub returns_to_archive: Option<bool>,
    pub unread: Option<bool>,
    pub starred: Option<bool>,
    pub snoozed_until: Option<Option<String>>,
    pub labels: Option<Vec<String>>,
    pub label_counts: Option<Option<BTreeMap<String, u64>>>,
}

impl Patch {
    pub fn from_state(state: &MessageState, direction: Direction) -> Self {
        Self {
            folder: Some(MailFolder::from_server(
                &state.mailbox_state,
                direction,
                state.folder_id.as_deref(),
            )),
            folder_id: Some(state.folder_id.clone()),
            returns_to_archive: Some(state.returns_to_archive),
            unread: Some(!state.read),
            starred: Some(state.starred),
            snoozed_until: Some(state.snoozed_until.clone()),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewSender {
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub address: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PreviewRecipient {
    #[serde(default)]
    pub display: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, Default)]
pub struct PreviewFlags {
    pub bimi_domain: Option<String>,
    pub calendar: Option<String>,
    pub imported: bool,
    pub unsubscribe: serde_json::Value,
    pub reply: Option<ReplyRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyRef {
    pub source: String,
    pub mode: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Preview {
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub sender: PreviewSender,
    #[serde(default)]
    pub recipients: Vec<PreviewRecipient>,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub delivered_to: String,
    #[serde(default)]
    pub reply_to: serde_json::Value,
    #[serde(default, deserialize_with = "flags")]
    pub flags: PreviewFlags,
}

fn flags<'de, D: serde::Deserializer<'de>>(de: D) -> Result<PreviewFlags, D::Error> {
    let value = serde_json::Value::deserialize(de)?;
    let text = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_owned);
    Ok(PreviewFlags {
        bimi_domain: text("bimi_domain"),
        calendar: text("calendar"),
        imported: value.get("imported").and_then(|v| v.as_bool()) == Some(true),
        unsubscribe: value
            .get("unsubscribe")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
        reply: value.get("reply").and_then(|r| {
            Some(ReplyRef {
                source: r.get("source")?.as_str()?.to_owned(),
                mode: r.get("mode")?.as_str()?.to_owned(),
            })
        }),
    })
}

pub fn decrypt(
    ks: &Keystore,
    account_id: &str,
    encrypted_b64: Option<&str>,
) -> Result<Preview, String> {
    use base64::Engine as _;
    let Some(b64) = encrypted_b64 else {
        return Err("missing_preview".to_owned());
    };
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| "invalid_ciphertext".to_owned())?;
    let plain = ks
        .decrypt_bytes(account_id, &ciphertext, None)
        .map_err(str::to_owned)?;
    serde_json::from_slice(&plain).map_err(|_| "invalid_preview".to_owned())
}

pub fn decrypt_item(ks: &Keystore, account_id: &str, item: &MessageListItem) -> MailRow {
    match decrypt(ks, account_id, item.encrypted_preview.as_deref()) {
        Ok(preview) => MailRow::from_item(item, &preview),
        Err(code) => MailRow::fallback(item, &code),
    }
}

fn subject(raw: &str) -> String {
    let decoded = thelemail_mime::decode_words(raw);
    if decoded.is_empty() {
        "(no subject)".to_owned()
    } else {
        decoded
    }
}

pub fn reply_to_parties(value: &serde_json::Value) -> Option<Vec<Party>> {
    let list = value.as_array()?;
    if list.len() > MAX_REPLY_TO {
        return None;
    }
    let out: Vec<Party> = list
        .iter()
        .filter_map(|v| {
            let address = v.get("address")?.as_str()?.trim();
            if address.is_empty() {
                return None;
            }
            Some(Party {
                display: v
                    .get("display")
                    .and_then(|d| d.as_str())
                    .unwrap_or_default()
                    .to_owned(),
                address: address.to_owned(),
                offsite: v.get("offsite").and_then(|o| o.as_bool()) == Some(true),
            })
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

fn https_url(value: Option<&serde_json::Value>) -> Option<String> {
    let raw = value?.as_str()?;
    if raw.len() > MAX_UNSUBSCRIBE_URI {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    let ok = url.scheme() == "https"
        && url.host_str().is_some_and(|h| !h.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none_or(|p| p == 443);
    ok.then(|| raw.to_owned())
}

fn tag_ok(tag: &str) -> bool {
    (1..=128).contains(&tag.len())
        && tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn unsubscribe(raw: &serde_json::Value) -> Option<Unsubscribe> {
    let value = raw.as_object()?;
    let mut links = Unsubscribe::default();
    if let Some(oc) = value.get("one_click").and_then(|v| v.as_object())
        && let Some(url) = https_url(oc.get("url"))
        && let Some(tag) = oc.get("tag").and_then(|t| t.as_str())
        && tag_ok(tag)
    {
        links.one_click = Some((url, tag.to_owned()));
    }
    links.mailto = value
        .get("mailto")
        .and_then(|v| v.as_str())
        .filter(|v| v.len() <= MAX_UNSUBSCRIBE_URI && v.to_ascii_lowercase().starts_with("mailto:"))
        .map(str::to_owned);
    links.page = https_url(value.get("https"));
    (links.one_click.is_some() || links.mailto.is_some() || links.page.is_some()).then_some(links)
}

pub fn parse_epoch(raw: &str) -> Option<i64> {
    raw.parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond())
}
