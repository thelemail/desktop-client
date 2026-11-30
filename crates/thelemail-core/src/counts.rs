use std::sync::Arc;

use thelemail_state::Resource;
use thelemail_store::counts::{self as stored, CountRow};

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::messages::{self, CollectionUnread, MailboxCounts};
use crate::{Core, CoreEvent};

const INBOX: &str = "inbox";
const STARRED: &str = "starred";
const SPAM: &str = "spam";
const SNOOZED: &str = "snoozed";
const DRAFTS: &str = "drafts";
const FOLDER: &str = "f:";
const LABEL: &str = "l:";
const OWNED: [&str; 7] = [INBOX, STARRED, SPAM, SNOOZED, DRAFTS, "f:*", "l:*"];

#[derive(Default)]
pub struct Counts {
    store: Store<MailboxCounts>,
}

impl Counts {
    pub fn get(&self, account_id: &str) -> Resource<MailboxCounts, ApiError> {
        self.store.get(account_id)
    }

    pub fn data(&self, account_id: &str) -> Option<MailboxCounts> {
        self.store.data(account_id)
    }

    pub(crate) fn is_started(&self, account_id: &str) -> bool {
        self.store.is_started(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
    }

    pub(crate) fn adjust(&self, account_id: &str, inbox: i64, spam: i64) -> bool {
        self.store.update(account_id, |c| {
            c.inbox = c.inbox.saturating_add_signed(inbox);
            c.spam = c.spam.saturating_add_signed(spam);
        })
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
    }
}

pub(crate) fn to_rows(counts: &MailboxCounts) -> Vec<CountRow> {
    let mut rows = vec![
        CountRow::new(INBOX, 0, counts.inbox),
        CountRow::new(STARRED, counts.starred, 0),
        CountRow::new(SPAM, 0, counts.spam),
        CountRow::new(SNOOZED, counts.snoozed, 0),
        CountRow::new(DRAFTS, counts.drafts, 0),
    ];
    for (prefix, map) in [(FOLDER, &counts.folders), (LABEL, &counts.labels)] {
        rows.extend(
            map.iter()
                .map(|(id, c)| CountRow::new(format!("{prefix}{id}"), c.subtree, c.direct)),
        );
    }
    rows
}

pub(crate) fn from_rows(rows: &[CountRow]) -> Option<MailboxCounts> {
    let mut counts = MailboxCounts::default();
    let mut seen = false;
    for row in rows {
        let unread = CollectionUnread {
            direct: row.unread,
            subtree: row.total,
        };
        match row.scope.as_str() {
            INBOX => {
                counts.inbox = row.unread;
                seen = true;
            }
            STARRED => counts.starred = row.total,
            SPAM => counts.spam = row.unread,
            SNOOZED => counts.snoozed = row.total,
            DRAFTS => counts.drafts = row.total,
            scope => {
                if let Some(id) = scope.strip_prefix(FOLDER) {
                    counts.folders.insert(id.to_owned(), unread);
                } else if let Some(id) = scope.strip_prefix(LABEL) {
                    counts.labels.insert(id.to_owned(), unread);
                }
            }
        }
    }
    seen.then_some(counts)
}

pub fn snapshot(core: &Core, account_id: &str) -> Vec<CountRow> {
    core.mirror()
        .with_conn(account_id, |conn| {
            stored::all(conn).map_err(|e| e.to_string())
        })
        .unwrap_or_default()
}

pub fn restore(core: &Core, account_id: &str, rows: &[CountRow]) {
    if let Some(counts) = from_rows(rows)
        && core.counts().store.seed(account_id, counts)
    {
        core.emit(CoreEvent::CountsChanged {
            account_id: account_id.to_owned(),
        });
    }
}

fn persist(core: &Core, account_id: &str, counts: &MailboxCounts) {
    let rows = to_rows(counts);
    let now = crate::mirror::now_iso();
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::replace(conn, &OWNED, &rows, &now).map_err(|e| e.to_string())
    }) {
        tracing::debug!("counts: snapshot not saved for {account_id}: {err}");
    }
}

pub async fn load(core: &Arc<Core>, account_id: &str) -> Option<Result<(), ApiError>> {
    let loaded = core
        .counts()
        .store
        .load(account_id, || messages::counts(core.api(), account_id))
        .await?;
    if matches!(loaded, Loaded::Unchanged) {
        return None;
    }
    let value = core.counts().get(account_id);
    if value.error().is_none()
        && let Some(counts) = value.data().cloned()
    {
        let saving = core.clone();
        let id = account_id.to_owned();
        let _ = tokio::task::spawn_blocking(move || persist(&saving, &id, &counts)).await;
    }
    core.emit(CoreEvent::CountsChanged {
        account_id: account_id.to_owned(),
    });
    Some(match value.error() {
        Some(err) => Err(err.clone()),
        None => Ok(()),
    })
}

pub fn refresh(core: &Arc<Core>, account_id: &str) {
    if !core.counts().is_started(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        load(&core, &account_id).await;
    });
}

#[cfg(test)]
mod tests;
