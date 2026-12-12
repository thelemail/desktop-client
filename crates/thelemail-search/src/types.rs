use std::collections::BTreeMap;

use serde::Deserialize;

pub mod kind {
    pub const MESSAGE: i64 = 1;
    pub const DRAFT: i64 = 2;
    pub const SCHEDULED: i64 = 3;
}

pub mod field {
    pub const SUBJECT: i64 = 1;
    pub const PARTICIPANT: i64 = 2;
    pub const BODY: i64 = 3;
    pub const QUOTED: i64 = 4;
    pub const ATTACHMENT_NAME: i64 = 5;
    pub const ATTACHMENT_TEXT: i64 = 6;
    pub const IDENTIFIER: i64 = 7;
    pub const SIGNATURE: i64 = 8;
}

pub mod role {
    pub const FROM: i64 = 1;
    pub const TO: i64 = 2;
    pub const CC: i64 = 3;
    pub const BCC: i64 = 4;
    pub const REPLY_TO: i64 = 5;
    pub const SENDER: i64 = 6;
    pub const DELIVERED_TO: i64 = 7;
}

pub mod flag {
    pub const READ: i64 = 1 << 0;
    pub const STARRED: i64 = 1 << 1;
    pub const INBOX: i64 = 1 << 2;
    pub const ARCHIVE: i64 = 1 << 3;
    pub const SENT: i64 = 1 << 4;
    pub const SPAM: i64 = 1 << 5;
    pub const TRASH: i64 = 1 << 6;
    pub const SNOOZED: i64 = 1 << 7;
    pub const ATTACHMENTS: i64 = 1 << 8;
    pub const ALL: i64 = (1 << 9) - 1;
}

pub mod dimension {
    pub const METADATA: i64 = 1;
    pub const BODY: i64 = 2;
    pub const ATTACHMENT_METADATA: i64 = 3;
    pub const ATTACHMENT_TEXT: i64 = 4;
    pub const OCR: i64 = 5;
    pub const SEMANTIC: i64 = 6;
}

pub mod coverage {
    pub const PENDING: i64 = 0;
    pub const PROCESSING: i64 = 1;
    pub const COMPLETE: i64 = 2;
    pub const UNSUPPORTED: i64 = 3;
    pub const LOCKED: i64 = 4;
    pub const FAILED: i64 = 5;
    pub const RESOURCE_LIMITED: i64 = 6;
    pub const EXCLUDED_BY_USER: i64 = 7;
    pub const DELETED: i64 = 8;
    pub const PASSWORD_REQUIRED: i64 = 9;
    pub const PARTIAL: i64 = 10;
    pub const TIMEOUT: i64 = 11;
}

pub const COLLECTION_FOLDER: i64 = 1;
pub const COLLECTION_LABEL: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CollectionType {
    Folder,
    Label,
}

impl CollectionType {
    pub fn code(self) -> i64 {
        match self {
            CollectionType::Folder => COLLECTION_FOLDER,
            CollectionType::Label => COLLECTION_LABEL,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Participant {
    pub role: i64,
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Collection {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: CollectionType,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub attachment_id: String,
    pub filename: String,
    pub mime: String,
    pub size: i64,
    #[serde(default)]
    pub inline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    pub field: i64,
    pub text: String,
    #[serde(default)]
    pub attachment_id: Option<String>,
    #[serde(default)]
    pub locator: Option<i64>,
    #[serde(default)]
    pub place: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchDocument {
    pub kind: i64,
    pub source_id: String,
    pub content_revision: i64,
    pub metadata_revision: i64,
    pub thread_id: Option<String>,
    pub message_id: Option<String>,
    #[serde(default)]
    pub list_id: Option<String>,
    pub date: i64,
    pub size: i64,
    pub flags: i64,
    pub known_flags: i64,
    pub collections: Vec<Collection>,
    pub subject: Option<String>,
    pub participants: Vec<Participant>,
    pub attachments: Vec<Attachment>,
    pub parts: Vec<Part>,
    pub coverage: BTreeMap<i64, i64>,
    #[serde(default)]
    pub size_version: Option<i64>,
    #[serde(default)]
    pub warnings: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceMetadata {
    pub metadata_revision: i64,
    pub thread_id: Option<String>,
    pub date: i64,
    pub flags: i64,
    pub known_flags: i64,
    pub collections: Vec<Collection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceKey {
    pub kind: i64,
    pub source_id: String,
}

impl SourceKey {
    pub fn message(id: impl Into<String>) -> Self {
        Self {
            kind: kind::MESSAGE,
            source_id: id.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PutResult {
    Inserted,
    Replaced,
    Metadata,
    Unchanged,
    Stale,
}
