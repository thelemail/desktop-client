use std::sync::Arc;

use super::query::SystemFolder;
use super::row::{Direction, MailRow};
use super::stream::insert_by_epoch;
use super::{Book, changed, fetch_decrypted, subtree_of};
use crate::Core;
use crate::api::messages::Sort;
use crate::realtime::Hint;
use crate::realtime::{Action, Entity};

pub fn apply_hint(core: &Arc<Core>, hint: &Hint) {
    if !matches!(hint.kind.entity, Entity::Message | Entity::Thread) {
        return;
    }
    let account_id = hint.account_id.clone();
    if let Some(root) = &hint.thread_id {
        super::touch_thread(core, &account_id, root);
    }
    let Some(id) = hint.id.clone() else {
        return;
    };
    if hint.kind.is(Entity::Message, Action::Deleted) {
        core.mailbox().with_book(&account_id, |b| b.remove(&id));
        changed(core, &account_id);
        return;
    }
    if !(hint.kind.is(Entity::Message, Action::Created)
        || hint.kind.is(Entity::Message, Action::Updated))
    {
        return;
    }
    let epoch = core.mailbox().with_book(&account_id, |b| {
        if b.streams.is_empty() && b.pinned.is_none() {
            return None;
        }
        if let Some(rev) = hint.rev {
            let prev = b.revs.get(&id).copied().unwrap_or(-1);
            if prev >= rev {
                return None;
            }
            b.revs.insert(id.clone(), rev);
        }
        Some(b.epoch)
    });
    let Some(epoch) = epoch else {
        return;
    };
    let core = core.clone();
    tokio::spawn(async move {
        let Ok(row) = fetch_decrypted(&core, &account_id, &id).await else {
            return;
        };
        if row.is_locked() {
            return;
        }
        place(&core, &account_id, epoch, row);
    });
}

pub(crate) fn place(core: &Arc<Core>, account_id: &str, epoch: u64, row: MailRow) {
    let subtree = subtree_of(core, account_id);
    let placed = core
        .mailbox()
        .with_live(account_id, epoch, |b| place_in(b, row, &subtree));
    if placed.is_some() {
        changed(core, account_id);
    }
}

pub(crate) fn place_in(book: &mut Book, row: MailRow, subtree: &dyn Fn(&str) -> Vec<String>) {
    let was_detached = book.detached.remove(&row.id).is_some();
    let keys: Vec<String> = book.streams.keys().cloned().collect();
    for key in keys {
        let auto_flush = book.auto_flush.contains(&key);
        let Some(stream) = book.streams.get_mut(&key) else {
            continue;
        };
        let query = stream.query.clone();
        if query.is_search() {
            continue;
        }
        let threaded = query.threaded();
        let row_key = row.key(threaded).to_owned();
        let existing_idx = stream.rows.iter().position(|r| r.key(threaded) == row_key);
        let existing = existing_idx.map(|i| stream.rows[i].clone());
        if let Some(existing) = &existing
            && existing.id != row.id
            && row.epoch < existing.epoch
        {
            continue;
        }
        if !query.matches(&row, subtree) {
            if let Some(i) = existing_idx {
                stream.rows_mut().remove(i);
            }
            continue;
        }
        if let (Some(i), Some(existing)) = (existing_idx, existing) {
            let mut next = row.clone();
            if threaded {
                next.thread_root_id = existing.thread_root_id.or(next.thread_root_id);
            }
            if existing.id == row.id || !auto_flush {
                stream.rows_mut()[i] = next;
                continue;
            }
            let exhausted = stream.exhausted;
            let mut rows = stream.rows.to_vec();
            rows.remove(i);
            let without = rows.clone();
            let at = insert_by_epoch(&mut rows, next, query.sort);
            let past_loaded = query.sort == Sort::Oldest && !exhausted && at + 1 == rows.len();
            stream.rows = Arc::new(if past_loaded { without } else { rows });
            continue;
        }
        if query.folder.is(SystemFolder::Inbox) && row.direction == Direction::Sent {
            continue;
        }
        if query.sort == Sort::Oldest {
            if stream.exhausted {
                stream.rows_mut().push(row.clone());
            }
            continue;
        }
        if stream.rows.first().is_some_and(|top| row.epoch < top.epoch) {
            let past_loaded = !stream.exhausted
                && stream
                    .rows
                    .last()
                    .is_some_and(|last| row.epoch < last.epoch);
            if !past_loaded {
                insert_by_epoch(stream.rows_mut(), row.clone(), query.sort);
            }
            continue;
        }
        if auto_flush {
            stream.rows_mut().insert(0, row.clone());
            continue;
        }
        let buffered = book.pending_new.entry(key.clone()).or_default();
        if let Some(same) = buffered.iter().find(|b| b.key(threaded) == row_key)
            && same.id != row.id
            && row.epoch < same.epoch
        {
            continue;
        }
        buffered.retain(|b| b.key(threaded) != row_key);
        buffered.insert(0, row.clone());
    }
    if was_detached && book.find(&row.id).is_none() {
        book.detached.insert(row.id.clone(), row.clone());
    }
    if let Some(pinned) = book.pinned.as_mut().filter(|p| p.id == row.id) {
        *pinned = row;
    }
}
