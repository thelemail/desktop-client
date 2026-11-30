use std::collections::BTreeMap;

use serde::Deserialize;

use super::{Api, ApiError, Call};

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

pub async fn counts(api: Api<'_>, account_id: &str) -> Result<MailboxCounts, ApiError> {
    api.json(account_id, Call::get("/v1/messages/counts?unit=threads"))
        .await
}
