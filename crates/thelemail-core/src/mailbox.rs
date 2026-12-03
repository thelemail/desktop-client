mod actions;
pub mod block;
pub mod body;
pub mod buckets;
pub mod headers;
pub mod invite;
mod load;
pub mod present;
pub mod query;
pub mod reader;
mod realtime;
pub mod report;
pub mod row;
mod searching;
pub mod selection;
pub mod sticky;
mod stream;
pub mod thread;
pub mod unsubscribe;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

pub use actions::{
    ActionError, BulkOutcome, LabelOutcome, MoveOutcome, MoveTarget, Undo, Verb, act, act_many,
    delete_forever, home_of, label, move_many, returns, undo, undo_many,
};
pub use load::{ensure_loaded, load_more, refresh, refresh_loaded, retry};
pub use query::{MailFolder, PAGE_SIZE, SearchSpec, SystemFolder, ViewQuery};
pub use realtime::apply_hint;
pub use row::{Direction, MailRow, Patch};
pub use stream::StreamSnapshot;

use crate::api::ApiError;
use crate::{Core, CoreEvent};
use stream::{Stream, insert_by_epoch};

#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    Found(Box<MailRow>),
    Missing,
    Error(Option<ApiError>),
}

#[derive(Default)]
pub(crate) struct Book {
    epoch: u64,
    streams: HashMap<String, Stream>,
    pending: HashMap<String, watch::Receiver<bool>>,
    first_page_tokens: HashMap<String, u64>,
    token_seq: u64,
    patch_seq: u64,
    patched_at: HashMap<String, u64>,
    detached: HashMap<String, MailRow>,
    pending_new: HashMap<String, Vec<MailRow>>,
    auto_flush: HashSet<String>,
    revs: HashMap<String, i64>,
    thread_ticks: HashMap<String, u64>,
    thread_sizes: HashMap<String, u64>,
    pinned: Option<MailRow>,
    lookups: HashMap<String, watch::Receiver<Option<Lookup>>>,
    chains: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    searches: HashMap<String, crate::search::SearchState>,
}

impl Book {
    fn find(&self, id: &str) -> Option<&MailRow> {
        self.streams
            .values()
            .find_map(|s| s.rows.iter().find(|r| r.id == id))
            .or_else(|| self.pinned.as_ref().filter(|p| p.id == id))
    }

    fn members(&self, id: &str) -> Vec<MailRow> {
        let Some(seed) = self.find(id).cloned() else {
            return Vec::new();
        };
        let key = seed.thread_key().to_owned();
        let mut out = vec![seed];
        let rows = self
            .streams
            .values()
            .flat_map(|s| s.rows.iter())
            .chain(self.pinned.iter());
        for row in rows {
            if row.thread_key() == key && !out.iter().any(|m| m.id == row.id) {
                out.push(row.clone());
            }
        }
        out
    }

    fn thread_size(&self, id: &str) -> u64 {
        let members = self.members(id);
        let Some(first) = members.first() else {
            return 0;
        };
        let noted = self
            .thread_sizes
            .get(first.thread_key())
            .copied()
            .unwrap_or(0);
        members
            .iter()
            .map(|m| m.thread_count.unwrap_or(1))
            .fold((members.len() as u64).max(noted), u64::max)
    }

    fn note_thread_size(&mut self, root: &str, size: u64) {
        let entry = self.thread_sizes.entry(root.to_owned()).or_insert(0);
        if size > *entry {
            *entry = size;
        }
    }

    fn touch_thread(&mut self, root: &str) {
        *self.thread_ticks.entry(root.to_owned()).or_insert(0) += 1;
    }

    fn patch(
        &mut self,
        id: &str,
        patch: &Patch,
        subtree: &dyn Fn(&str) -> Vec<String>,
    ) -> Option<MailRow> {
        let before = self.find(id).or_else(|| self.detached.get(id)).cloned();
        self.patch_seq += 1;
        self.patched_at.insert(id.to_owned(), self.patch_seq);
        let detached = self.detached.get(id).cloned();
        let mut dropped: Option<MailRow> = None;
        let mut restored = false;
        for stream in self.streams.values_mut() {
            match stream.rows.iter().position(|r| r.id == id) {
                Some(idx) => {
                    let mut next = stream.rows[idx].clone();
                    next.apply(patch);
                    let keep = stream.query.matches(&next, subtree);
                    let rows = stream.rows_mut();
                    if keep {
                        rows[idx] = next;
                    } else {
                        rows.remove(idx);
                        dropped = Some(next);
                    }
                }
                None => {
                    if stream.query.is_search() {
                        continue;
                    }
                    let Some(detached) = &detached else {
                        continue;
                    };
                    let mut candidate = detached.clone();
                    candidate.apply(patch);
                    if !stream.query.matches(&candidate, subtree) {
                        continue;
                    }
                    let sort = stream.query.sort;
                    insert_by_epoch(stream.rows_mut(), candidate, sort);
                    restored = true;
                }
            }
        }
        if let Some(row) = dropped {
            self.detached.insert(id.to_owned(), row);
        } else if restored {
            self.detached.remove(id);
        }
        if let Some(pinned) = self.pinned.as_mut().filter(|p| p.id == id) {
            pinned.apply(patch);
        }
        before
    }

    fn remove(&mut self, id: &str) {
        self.patch_seq += 1;
        self.patched_at.insert(id.to_owned(), self.patch_seq);
        self.detached.remove(id);
        for stream in self.streams.values_mut() {
            if let Some(idx) = stream.rows.iter().position(|r| r.id == id) {
                stream.rows_mut().remove(idx);
            }
        }
        if self.pinned.as_ref().is_some_and(|p| p.id == id) {
            self.pinned = None;
        }
    }

    fn chain(&mut self, id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.chains.entry(id.to_owned()).or_default().clone()
    }
}

const REFRESH_COALESCE: std::time::Duration = std::time::Duration::from_millis(750);

#[derive(Default)]
pub struct Mailbox {
    books: Mutex<HashMap<String, Book>>,
    epochs: AtomicU64,
    coalescing: Mutex<HashSet<String>>,
}

impl Mailbox {
    pub(crate) fn with_book<R>(&self, account_id: &str, f: impl FnOnce(&mut Book) -> R) -> R {
        let mut books = self.books.lock().expect("mailbox books");
        let book = books.entry(account_id.to_owned()).or_insert_with(|| Book {
            epoch: self.epochs.fetch_add(1, Ordering::SeqCst) + 1,
            ..Book::default()
        });
        f(book)
    }

    pub(crate) fn with_live<R>(
        &self,
        account_id: &str,
        epoch: u64,
        f: impl FnOnce(&mut Book) -> R,
    ) -> Option<R> {
        let mut books = self.books.lock().expect("mailbox books");
        books
            .get_mut(account_id)
            .filter(|b| b.epoch == epoch)
            .map(f)
    }

    fn read<R>(&self, account_id: &str, f: impl FnOnce(&Book) -> R) -> Option<R> {
        self.books
            .lock()
            .expect("mailbox books")
            .get(account_id)
            .map(f)
    }

    pub fn forget(&self, account_id: &str) {
        self.books.lock().expect("mailbox books").remove(account_id);
    }

    pub fn forget_all(&self) {
        self.books.lock().expect("mailbox books").clear();
    }

    pub fn snapshot(&self, account_id: &str, query: &ViewQuery) -> StreamSnapshot {
        self.read(account_id, |b| {
            b.streams.get(&query.key()).map(Stream::snapshot)
        })
        .flatten()
        .unwrap_or_default()
    }

    pub fn search_state(
        &self,
        account_id: &str,
        query: &ViewQuery,
    ) -> Option<crate::search::SearchState> {
        self.read(account_id, |b| b.searches.get(&query.key()).cloned())
            .flatten()
    }

    pub fn find(&self, account_id: &str, id: &str) -> Option<MailRow> {
        self.read(account_id, |b| b.find(id).cloned()).flatten()
    }

    pub fn find_any(&self, account_id: &str, id: &str) -> Option<MailRow> {
        self.read(account_id, |b| {
            b.find(id).or_else(|| b.detached.get(id)).cloned()
        })
        .flatten()
    }

    pub fn find_thread(&self, account_id: &str, key: &str) -> Option<MailRow> {
        self.read(account_id, |b| {
            b.streams
                .values()
                .flat_map(|s| s.rows.iter())
                .chain(b.pinned.iter())
                .find(|r| r.thread_key() == key)
                .cloned()
        })
        .flatten()
    }

    pub fn pinned(&self, account_id: &str) -> Option<MailRow> {
        self.read(account_id, |b| b.pinned.clone()).flatten()
    }

    pub fn pin(&self, account_id: &str, row: Option<MailRow>) {
        self.with_book(account_id, |b| b.pinned = row);
    }

    pub fn thread_members(&self, account_id: &str, id: &str) -> Vec<MailRow> {
        self.read(account_id, |b| b.members(id)).unwrap_or_default()
    }

    pub fn thread_size(&self, account_id: &str, id: &str) -> u64 {
        self.read(account_id, |b| b.thread_size(id)).unwrap_or(0)
    }

    pub fn note_thread_size(&self, account_id: &str, root: &str, size: u64) {
        self.with_book(account_id, |b| b.note_thread_size(root, size));
    }

    pub fn note_reply_sent(&self, account_id: &str, id: &str) {
        self.with_book(account_id, |b| {
            let Some(root) = b.find(id).map(|r| r.thread_key().to_owned()) else {
                return;
            };
            let size = b.thread_size(id).max(1) + 1;
            b.note_thread_size(&root, size);
        });
    }

    pub fn thread_tick(&self, account_id: &str, root: &str) -> u64 {
        self.read(account_id, |b| b.thread_ticks.get(root).copied())
            .flatten()
            .unwrap_or(0)
    }

    pub fn loaded_queries(&self, account_id: &str) -> Vec<ViewQuery> {
        self.read(account_id, |b| {
            b.streams.values().map(|s| s.query.clone()).collect()
        })
        .unwrap_or_default()
    }

    pub fn pending_for(&self, account_id: &str, query: &ViewQuery) -> usize {
        self.read(account_id, |b| {
            b.pending_new.get(&query.key()).map(Vec::len)
        })
        .flatten()
        .unwrap_or(0)
    }

    pub fn messages_from(&self, account_id: &str, address: &str) -> Vec<MailRow> {
        let wanted = address.trim().to_lowercase();
        if wanted.is_empty() {
            return Vec::new();
        }
        self.read(account_id, |b| {
            let mut out: Vec<MailRow> = Vec::new();
            let rows = b
                .streams
                .values()
                .flat_map(|s| s.rows.iter())
                .chain(b.pinned.iter());
            for row in rows {
                if row.direction == Direction::Received
                    && row.from_addr.trim().to_lowercase() == wanted
                    && !out.iter().any(|r| r.id == row.id)
                {
                    out.push(row.clone());
                }
            }
            out
        })
        .unwrap_or_default()
    }
}

pub async fn reopen_locked(core: Arc<Core>, account_id: String) {
    reopen_where(&core, &account_id, |s| {
        s.rows.iter().any(MailRow::is_locked)
    })
    .await;
}

pub async fn reopen_sealed(core: Arc<Core>, account_id: String) {
    reopen_where(&core, &account_id, |s| {
        s.loading || s.rows.iter().any(MailRow::waits_for_key)
    })
    .await;
}

async fn reopen_where(core: &Arc<Core>, account_id: &str, stale: fn(&Stream) -> bool) {
    let found = core
        .mailbox()
        .with_book(account_id, |b| b.streams.values().any(stale));
    if found {
        refresh_loaded(core, account_id).await;
    }
}

pub(crate) fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::MailboxChanged {
        account_id: account_id.to_owned(),
    });
}

pub(crate) fn subtree_of(core: &Core, account_id: &str) -> impl Fn(&str) -> Vec<String> {
    let nodes = core.collections().live(account_id);
    move |id: &str| crate::collections::subtree_ids(&nodes, id)
}

pub fn patch(core: &Arc<Core>, account_id: &str, id: &str, patch: &Patch) {
    let subtree = subtree_of(core, account_id);
    let before = core
        .mailbox()
        .with_book(account_id, |b| b.patch(id, patch, &subtree));
    if let Some(before) = before {
        let mut after = before.clone();
        after.apply(patch);
        adjust_badges(core, account_id, &before, &after);
    }
    changed(core, account_id);
}

fn adjust_badges(core: &Core, account_id: &str, before: &MailRow, after: &MailRow) {
    if before.direction != Direction::Received || before.thread_count.unwrap_or(1) > 1 {
        return;
    }
    let weight =
        |row: &MailRow, folder: SystemFolder| i64::from(row.unread && row.folder.is(folder));
    let inbox = weight(after, SystemFolder::Inbox) - weight(before, SystemFolder::Inbox);
    let spam = weight(after, SystemFolder::Spam) - weight(before, SystemFolder::Spam);
    if (inbox != 0 || spam != 0) && core.counts().adjust(account_id, inbox, spam) {
        core.emit(CoreEvent::CountsChanged {
            account_id: account_id.to_owned(),
        });
    }
}

pub fn refresh_soon(core: &Arc<Core>, account_id: &str) {
    let first = core
        .mailbox()
        .coalescing
        .lock()
        .expect("mailbox coalescing")
        .insert(account_id.to_owned());
    if !first {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(REFRESH_COALESCE).await;
        core.mailbox()
            .coalescing
            .lock()
            .expect("mailbox coalescing")
            .remove(&account_id);
        refresh_loaded(&core, &account_id).await;
    });
}

pub fn flush_pending(core: &Arc<Core>, account_id: &str, query: &ViewQuery) {
    let key = query.key();
    let flushed = core.mailbox().with_book(account_id, |b| {
        let Some(buffered) = b.pending_new.remove(&key).filter(|v| !v.is_empty()) else {
            return false;
        };
        if let Some(stream) = b.streams.get_mut(&key) {
            let rows = stream::flushed(&buffered, &stream.rows, query.threaded());
            stream.rows = Arc::new(rows);
        }
        true
    });
    if flushed {
        changed(core, account_id);
    }
}

pub fn set_auto_flush(core: &Arc<Core>, account_id: &str, query: &ViewQuery, on: bool) {
    let key = query.key();
    core.mailbox().with_book(account_id, |b| {
        if on {
            b.auto_flush.insert(key);
        } else {
            b.auto_flush.remove(&key);
        }
    });
    if on {
        flush_pending(core, account_id, query);
    }
}

pub fn touch_thread(core: &Arc<Core>, account_id: &str, root: &str) {
    core.mailbox()
        .with_book(account_id, |b| b.touch_thread(root));
    changed(core, account_id);
}

pub async fn resolve(core: &Arc<Core>, account_id: &str, id: &str) -> Lookup {
    enum Step {
        Found(Box<MailRow>),
        Wait(watch::Receiver<Option<Lookup>>),
        Run(u64, watch::Sender<Option<Lookup>>),
    }
    let step = core.mailbox().with_book(account_id, |b| {
        if let Some(row) = b.find(id) {
            return Step::Found(Box::new(row.clone()));
        }
        if let Some(rx) = b.lookups.get(id) {
            return Step::Wait(rx.clone());
        }
        let (tx, rx) = watch::channel(None);
        b.lookups.insert(id.to_owned(), rx);
        Step::Run(b.epoch, tx)
    });
    let (epoch, tx) = match step {
        Step::Found(row) => return Lookup::Found(row),
        Step::Wait(mut rx) => {
            return match rx.wait_for(Option::is_some).await {
                Ok(v) => v.clone().unwrap_or(Lookup::Error(None)),
                Err(_) => Lookup::Error(None),
            };
        }
        Step::Run(epoch, tx) => (epoch, tx),
    };
    let result = match fetch_decrypted(core, account_id, id).await {
        Ok(row) => {
            let pinned = core.mailbox().with_live(account_id, epoch, |b| {
                b.pinned = Some(row.clone());
            });
            match pinned {
                Some(()) => {
                    changed(core, account_id);
                    Lookup::Found(Box::new(row))
                }
                None => Lookup::Error(None),
            }
        }
        Err(ApiError::NotFound(_)) => Lookup::Missing,
        Err(err) => Lookup::Error(Some(err)),
    };
    core.mailbox().with_live(account_id, epoch, |b| {
        b.lookups.remove(id);
    });
    let _ = tx.send(Some(result.clone()));
    result
}

pub(crate) async fn fetch_decrypted(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
) -> Result<MailRow, ApiError> {
    let detail = crate::api::messages::get(core.api(), account_id, id).await?;
    let item = detail.as_list_item();
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || row::decrypt_item(worker.keystore(), &account, &item))
        .await
        .map_err(|_| ApiError::Request)
}

#[cfg(test)]
mod reader_tools_tests;
#[cfg(test)]
mod tests;
