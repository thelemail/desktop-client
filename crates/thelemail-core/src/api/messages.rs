use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobPointer {
    pub path: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub key_fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentDetail {
    pub id: String,
    #[serde(default)]
    pub ordinal: i64,
    #[serde(default)]
    pub pointer: BlobPointer,
    #[serde(default)]
    pub is_inline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct CollectionUnread {
    pub direct: u64,
    pub subtree: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct MailboxCounts {
    pub inbox: u64,
    pub starred: u64,
    pub spam: u64,
    pub snoozed: u64,
    pub drafts: u64,
    #[serde(default)]
    pub folders: BTreeMap<String, CollectionUnread>,
    #[serde(default)]
    pub labels: BTreeMap<String, CollectionUnread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AttestedSender {
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageListItem {
    pub id: String,
    pub direction: String,
    #[serde(default)]
    pub source: String,
    pub mailbox_state: String,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub read: bool,
    pub stored_at: String,
    #[serde(default)]
    pub body_size_bytes: i64,
    #[serde(default)]
    pub attachment_count: i64,
    #[serde(default)]
    pub thread_root_id: Option<String>,
    #[serde(default)]
    pub thread_count: Option<i64>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub returns_to_archive: bool,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub snoozed_until: Option<String>,
    #[serde(default)]
    pub encrypted_preview: Option<String>,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub signature_status: Option<String>,
    #[serde(default)]
    pub signer_key_fingerprint: Option<String>,
    #[serde(default)]
    pub signer_delegation_id: Option<String>,
    #[serde(default)]
    pub sent_via_alias_id: Option<String>,
    #[serde(default)]
    pub sent_by_account_id: Option<String>,
    #[serde(default)]
    pub attested_sender: Option<AttestedSender>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageListResponse {
    pub items: Vec<MessageListItem>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListItem {
    pub thread_key: String,
    pub latest: MessageListItem,
    pub message_count: u64,
    #[serde(default)]
    pub unread_count: u64,
    #[serde(default)]
    pub has_attachments: bool,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub label_counts: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadListResponse {
    pub items: Vec<ThreadListItem>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageDetail {
    pub id: String,
    pub direction: String,
    #[serde(default)]
    pub source: String,
    pub stored_at: String,
    #[serde(default)]
    pub encrypted_preview: Option<String>,
    pub mailbox_state: String,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub snoozed_until: Option<String>,
    #[serde(default)]
    pub thread_root_id: Option<String>,
    #[serde(default)]
    pub thread_count: Option<i64>,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub returns_to_archive: bool,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub attachments: Vec<AttachmentDetail>,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub signature_status: Option<String>,
    #[serde(default)]
    pub signer_key_fingerprint: Option<String>,
    #[serde(default)]
    pub signer_delegation_id: Option<String>,
    #[serde(default)]
    pub sent_via_alias_id: Option<String>,
    #[serde(default)]
    pub sent_by_account_id: Option<String>,
    #[serde(default)]
    pub attested_sender: Option<AttestedSender>,
    #[serde(default)]
    pub external_message_id: Option<String>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub rsvp_status: Option<String>,
    #[serde(default)]
    pub rsvp_event_uid: Option<String>,
}

impl MessageDetail {
    pub fn as_list_item(&self) -> MessageListItem {
        MessageListItem {
            id: self.id.clone(),
            direction: self.direction.clone(),
            source: self.source.clone(),
            mailbox_state: self.mailbox_state.clone(),
            starred: self.starred,
            read: self.read,
            stored_at: self.stored_at.clone(),
            body_size_bytes: 0,
            attachment_count: self.attachments.iter().filter(|a| !a.is_inline).count() as i64,
            thread_root_id: self.thread_root_id.clone(),
            thread_count: self.thread_count,
            folder_id: self.folder_id.clone(),
            returns_to_archive: self.returns_to_archive,
            label_ids: self.label_ids.clone(),
            snoozed_until: self.snoozed_until.clone(),
            encrypted_preview: self.encrypted_preview.clone(),
            encrypted: self.encrypted,
            signature_status: self.signature_status.clone(),
            signer_key_fingerprint: self.signer_key_fingerprint.clone(),
            signer_delegation_id: self.signer_delegation_id.clone(),
            sent_via_alias_id: self.sent_via_alias_id.clone(),
            sent_by_account_id: self.sent_by_account_id.clone(),
            attested_sender: self.attested_sender.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResponse {
    pub thread_root_id: String,
    pub items: Vec<MessageDetail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageState {
    pub id: String,
    pub mailbox_state: String,
    #[serde(default)]
    pub folder_id: Option<String>,
    #[serde(default)]
    pub returns_to_archive: bool,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub snoozed_until: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    Inbox,
    Archive,
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchOutcome {
    Ok,
    NotFound,
    TooManyLabels,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    pub message_id: String,
    pub outcome: BatchOutcome,
    #[serde(default)]
    pub state: Option<MessageState>,
    #[serde(default)]
    pub label_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BatchResponse {
    pub results: Vec<BatchResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSelector {
    pub unit: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mailbox: Option<Destination>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub label_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub descendants: Option<bool>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub starred: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub has_attachments: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionCount {
    pub units: u64,
    pub messages: u64,
    #[serde(default)]
    pub label_counts: BTreeMap<String, u64>,
    pub as_of: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionProgress {
    pub units: u64,
    pub messages: u64,
    #[serde(default)]
    pub failures: Vec<BatchResult>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
}

impl Sort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Newest => "newest",
            Self::Oldest => "oldest",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListParams {
    pub direction: Option<&'static str>,
    pub mailbox: Option<&'static str>,
    pub starred: bool,
    pub unread: bool,
    pub has_attachments: bool,
    pub folder_id: Option<String>,
    pub label_ids: Vec<String>,
    pub direct: bool,
    pub sort: Sort,
    pub cursor: Option<String>,
    pub limit: usize,
}

impl ListParams {
    pub fn query(&self) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        if let Some(direction) = self.direction {
            q.append_pair("direction", direction);
        }
        if let Some(mailbox) = self.mailbox {
            q.append_pair("mailbox", mailbox);
        }
        if self.starred {
            q.append_pair("starred", "true");
        }
        if self.unread {
            q.append_pair("unread", "true");
        }
        if self.has_attachments {
            q.append_pair("hasAttachments", "true");
        }
        if let Some(folder_id) = &self.folder_id {
            q.append_pair("folderId", folder_id);
        }
        if !self.label_ids.is_empty() {
            q.append_pair("labelIds", &self.label_ids.join(","));
        }
        if self.direct {
            q.append_pair("descendants", "false");
        }
        q.append_pair("sort", self.sort.as_str());
        if let Some(cursor) = &self.cursor {
            q.append_pair("cursor", cursor);
        }
        if self.limit > 0 {
            q.append_pair("limit", &self.limit.to_string());
        }
        q.finish()
    }
}

fn message_path(id: &str, suffix: &str) -> String {
    let id = crate::guard::encode_uri_component(id);
    if suffix.is_empty() {
        format!("/v1/messages/{id}")
    } else {
        format!("/v1/messages/{id}/{suffix}")
    }
}

pub async fn counts(api: Api<'_>, account_id: &str) -> Result<MailboxCounts, ApiError> {
    api.json(account_id, Call::get("/v1/messages/counts?unit=threads"))
        .await
}

pub async fn list_messages(
    api: Api<'_>,
    account_id: &str,
    params: &ListParams,
) -> Result<MessageListResponse, ApiError> {
    api.json(
        account_id,
        Call::get(format!("/v1/messages?{}", params.query())),
    )
    .await
}

pub async fn list_threads(
    api: Api<'_>,
    account_id: &str,
    params: &ListParams,
) -> Result<ThreadListResponse, ApiError> {
    let params = ListParams {
        direction: None,
        ..params.clone()
    };
    api.json(
        account_id,
        Call::get(format!("/v1/threads?{}", params.query())),
    )
    .await
}

pub const BODY_BATCH_LIMIT: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyStatus {
    Ready,
    Gone,
    Deferred,
    Single,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchedBody {
    pub id: String,
    pub status: BodyStatus,
    #[serde(default)]
    pub body: Option<BlobPointer>,
    #[serde(default)]
    pub attachments: Vec<AttachmentDetail>,
    #[serde(skip)]
    pub ciphertext: Vec<u8>,
}

#[derive(Deserialize)]
struct BodyManifest {
    items: Vec<BatchedBody>,
}

pub async fn fetch_bodies(
    api: Api<'_>,
    account_id: &str,
    ids: &[String],
) -> Result<Vec<BatchedBody>, ApiError> {
    let url = api
        .net()
        .config()
        .api_base
        .join("v1/messages/bodies")
        .map_err(|_| ApiError::Request)?;
    let call = Call::post(url.to_string())
        .streamed()
        .json(&serde_json::json!({ "ids": ids }));
    let resp = api.send(account_id, call).await?;
    parse_bodies(&resp.body)
}

pub fn parse_bodies(raw: &[u8]) -> Result<Vec<BatchedBody>, ApiError> {
    let short = || ApiError::Decode("truncated body batch".to_owned());
    let (prefix, rest) = raw.split_at_checked(4).ok_or_else(short)?;
    let len = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    let (manifest, mut rest) = rest.split_at_checked(len).ok_or_else(short)?;
    let mut manifest: BodyManifest =
        serde_json::from_slice(manifest).map_err(|e| ApiError::Decode(e.to_string()))?;
    for item in &mut manifest.items {
        if item.status != BodyStatus::Ready {
            continue;
        }
        let size = item
            .body
            .as_ref()
            .and_then(|b| usize::try_from(b.size_bytes).ok())
            .ok_or_else(|| ApiError::Decode("ready body without a size".to_owned()))?;
        let (bytes, tail) = rest.split_at_checked(size).ok_or_else(short)?;
        item.ciphertext = bytes.to_vec();
        rest = tail;
    }
    if !rest.is_empty() {
        return Err(ApiError::Decode(
            "trailing bytes after the body batch".to_owned(),
        ));
    }
    Ok(manifest.items)
}

pub async fn get(api: Api<'_>, account_id: &str, id: &str) -> Result<MessageDetail, ApiError> {
    api.json(account_id, Call::get(message_path(id, ""))).await
}

pub async fn thread(api: Api<'_>, account_id: &str, id: &str) -> Result<ThreadResponse, ApiError> {
    api.json(account_id, Call::get(message_path(id, "thread")))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyPresenceEntry {
    pub alias_id: String,
    pub account_id: String,
    #[serde(default)]
    pub since: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ReplyPresence {
    #[serde(default)]
    pub replying: Vec<ReplyPresenceEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyPresenceStarted {
    pub ttl_seconds: u64,
}

pub async fn reply_presence(
    api: Api<'_>,
    account_id: &str,
    id: &str,
) -> Result<ReplyPresence, ApiError> {
    api.json(account_id, Call::get(message_path(id, "reply-presence")))
        .await
}

pub async fn start_reply_presence(
    api: Api<'_>,
    account_id: &str,
    id: &str,
) -> Result<ReplyPresenceStarted, ApiError> {
    api.json(account_id, Call::put(message_path(id, "reply-presence")))
        .await
}

pub async fn stop_reply_presence(api: Api<'_>, account_id: &str, id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete(message_path(id, "reply-presence")))
        .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateCall {
    Archive,
    Trash,
    Spam,
    Restore,
    Read,
    Unread,
    Star,
    Unstar,
    Unsnooze,
}

impl StateCall {
    fn call(self, id: &str) -> Call {
        match self {
            Self::Archive => Call::post(message_path(id, "archive")),
            Self::Trash => Call::post(message_path(id, "trash")),
            Self::Spam => Call::post(message_path(id, "spam")),
            Self::Restore => Call::post(message_path(id, "restore")),
            Self::Read => Call::post(message_path(id, "read")),
            Self::Unread => Call::delete(message_path(id, "read")),
            Self::Star => Call::post(message_path(id, "star")),
            Self::Unstar => Call::delete(message_path(id, "star")),
            Self::Unsnooze => Call::delete(message_path(id, "snooze")),
        }
    }
}

pub async fn set_state(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    call: StateCall,
) -> Result<MessageState, ApiError> {
    api.json(account_id, call.call(id)).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RsvpBody<'a> {
    status: &'a str,
    event_uid: &'a str,
}

pub async fn set_rsvp(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    status: &str,
    event_uid: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::patch(message_path(id, "rsvp")).json(&RsvpBody { status, event_uid }),
    )
    .await
}

#[derive(Serialize)]
struct SnoozeBody<'a> {
    until: &'a str,
}

pub async fn snooze(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    until: &str,
) -> Result<MessageState, ApiError> {
    api.json(
        account_id,
        Call::post(message_path(id, "snooze")).json(&SnoozeBody { until }),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MoveBody<'a> {
    folder_id: &'a str,
}

pub async fn move_to_folder(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    folder_id: &str,
) -> Result<MessageState, ApiError> {
    api.json(
        account_id,
        Call::post(message_path(id, "move")).json(&MoveBody { folder_id }),
    )
    .await
}

pub async fn move_to_inbox(
    api: Api<'_>,
    account_id: &str,
    id: &str,
) -> Result<MessageState, ApiError> {
    let resp = batch_move(api, account_id, &[id.to_owned()], Destination::Inbox, None).await?;
    resp.results
        .into_iter()
        .next()
        .filter(|r| r.outcome == BatchOutcome::Ok)
        .and_then(|r| r.state)
        .ok_or(ApiError::NotFound(None))
}

pub async fn delete(api: Api<'_>, account_id: &str, id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete(message_path(id, "")))
        .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchMoveBody<'a> {
    message_ids: &'a [String],
    destination: Destination,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_id: Option<&'a str>,
}

pub async fn batch_move(
    api: Api<'_>,
    account_id: &str,
    message_ids: &[String],
    destination: Destination,
    folder_id: Option<&str>,
) -> Result<BatchResponse, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/mail/batch/move").json(&BatchMoveBody {
            message_ids,
            destination,
            folder_id,
        }),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BatchLabelsBody<'a> {
    message_ids: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    add: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    remove: &'a [String],
}

pub async fn batch_labels(
    api: Api<'_>,
    account_id: &str,
    message_ids: &[String],
    add: &[String],
    remove: &[String],
) -> Result<BatchResponse, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/mail/batch/labels").json(&BatchLabelsBody {
            message_ids,
            add,
            remove,
        }),
    )
    .await
}

pub async fn selection_count(
    api: Api<'_>,
    account_id: &str,
    selector: &MailSelector,
) -> Result<SelectionCount, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/mail/selection/count").json(selector),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelectionMoveBody<'a> {
    selector: &'a MailSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
    destination: Destination,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_id: Option<&'a str>,
}

pub async fn selection_move(
    api: Api<'_>,
    account_id: &str,
    selector: &MailSelector,
    cursor: Option<&str>,
    destination: Destination,
    folder_id: Option<&str>,
) -> Result<SelectionProgress, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/mail/selection/move").json(&SelectionMoveBody {
            selector,
            cursor,
            destination,
            folder_id,
        }),
    )
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SelectionLabelsBody<'a> {
    selector: &'a MailSelector,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<&'a str>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    add: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    remove: &'a [String],
}

pub async fn selection_labels(
    api: Api<'_>,
    account_id: &str,
    selector: &MailSelector,
    cursor: Option<&str>,
    add: &[String],
    remove: &[String],
) -> Result<SelectionProgress, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/mail/selection/labels").json(&SelectionLabelsBody {
            selector,
            cursor,
            add,
            remove,
        }),
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Phishing,
    Spam,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRequest {
    pub kind: ReportKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_address: Option<String>,
}

pub async fn report(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    request: &ReportRequest,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::post(message_path(id, "report")).json(request),
    )
    .await
}

#[derive(Serialize)]
struct UnsubscribeBody<'a> {
    url: &'a str,
    tag: &'a str,
}

pub async fn unsubscribe(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    url: &str,
    tag: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::post(message_path(id, "unsubscribe")).json(&UnsubscribeBody { url, tag }),
    )
    .await
}

#[derive(Serialize)]
struct FetchImages<'a> {
    urls: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedImage {
    pub url: String,
    pub content_type: String,
    pub data_base64: String,
}

#[derive(Deserialize)]
struct FetchedImages {
    #[serde(default)]
    images: Vec<FetchedImage>,
}

pub async fn fetch_remote_images(
    api: Api<'_>,
    account_id: &str,
    urls: &[String],
) -> Result<Vec<FetchedImage>, ApiError> {
    let resp: FetchedImages = api
        .json(
            account_id,
            Call::post("/v1/images/fetch").json(&FetchImages { urls }),
        )
        .await?;
    Ok(resp.images)
}
