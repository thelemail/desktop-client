use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use futures_util::future::join_all;
use futures_util::{StreamExt, stream};
use thelemail_store::view::StateUpdate;

use super::query::{MailFolder, SystemFolder};
use super::row::{Direction, MailRow, Patch};
use super::{changed, patch, refresh_loaded};
use crate::Core;
use crate::api::ApiError;
use crate::api::messages::{
    self, BatchOutcome, Destination, MessageDetail, MessageState, StateCall,
};

pub const MESSAGES_PER_BATCH: usize = 200;
pub const LABELS_PER_BATCH: usize = 16;
const BULK_PARALLEL: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verb {
    Read,
    Unread,
    Star,
    Unstar,
    Archive,
    Trash,
    Spam,
    Restore,
    Inbox,
    Move(String),
    Snooze(String),
    Unsnooze,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionError {
    Failed(ApiError),
    Partial { failed: usize, total: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Undo {
    Return { id: String, previous: MailFolder },
    Unsnooze { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveTarget {
    Inbox,
    Archive,
    Folder(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MoveOutcome {
    pub ok: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BulkOutcome {
    pub ok: usize,
    pub failed: usize,
    pub undo: Vec<Undo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelOutcome {
    Ok,
    TooManyLabels,
    Missing(usize),
}

pub fn home_of(core: &Core, account_id: &str, row: &MailRow) -> MailFolder {
    if let Some(folder_id) = &row.folder_id
        && core.collections().folder_exists(account_id, folder_id)
    {
        return MailFolder::Folder(folder_id.clone());
    }
    if row.returns_to_archive {
        return MailFolder::System(SystemFolder::Archive);
    }
    by_direction(row.direction)
}

fn by_direction(direction: Direction) -> MailFolder {
    match direction {
        Direction::Sent => MailFolder::System(SystemFolder::Sent),
        Direction::Received => MailFolder::INBOX,
    }
}

fn optimistic(core: &Core, account_id: &str, row: &MailRow, verb: &Verb) -> Patch {
    let folder = |f: SystemFolder| Some(MailFolder::System(f));
    match verb {
        Verb::Read => Patch {
            unread: Some(false),
            ..Patch::default()
        },
        Verb::Unread => Patch {
            unread: Some(true),
            ..Patch::default()
        },
        Verb::Star => Patch {
            starred: Some(true),
            ..Patch::default()
        },
        Verb::Unstar => Patch {
            starred: Some(false),
            ..Patch::default()
        },
        Verb::Archive => Patch {
            folder: folder(SystemFolder::Archive),
            folder_id: Some(None),
            ..Patch::default()
        },
        Verb::Inbox => Patch {
            folder: Some(by_direction(row.direction)),
            folder_id: Some(None),
            returns_to_archive: Some(false),
            ..Patch::default()
        },
        Verb::Trash => Patch {
            folder: folder(SystemFolder::Trash),
            ..Patch::default()
        },
        Verb::Spam => Patch {
            folder: folder(SystemFolder::Spam),
            ..Patch::default()
        },
        Verb::Restore => Patch {
            folder: Some(home_of(core, account_id, row)),
            returns_to_archive: Some(false),
            ..Patch::default()
        },
        Verb::Move(id) => Patch {
            folder: Some(MailFolder::Folder(id.clone())),
            folder_id: Some(Some(id.clone())),
            ..Patch::default()
        },
        Verb::Snooze(until) => Patch {
            folder: folder(SystemFolder::Snoozed),
            snoozed_until: Some(Some(until.clone())),
            ..Patch::default()
        },
        Verb::Unsnooze => Patch {
            folder: Some(home_of(core, account_id, row)),
            snoozed_until: Some(None),
            returns_to_archive: Some(false),
            ..Patch::default()
        },
    }
}

fn member_patch(member: &MailRow, patch: &Patch) -> Patch {
    let mut out = patch.clone();
    if let Some(folder) = &patch.folder
        && (folder.is(SystemFolder::Inbox) || folder.is(SystemFolder::Sent))
    {
        out.folder = Some(by_direction(member.direction));
    }
    out
}

#[derive(Clone, Copy)]
enum ThreadVerb {
    Archive,
    Trash,
    Restore,
    Read,
    Spam,
    Inbox,
    Move,
}

fn thread_verb(verb: &Verb) -> Option<ThreadVerb> {
    Some(match verb {
        Verb::Archive => ThreadVerb::Archive,
        Verb::Trash => ThreadVerb::Trash,
        Verb::Restore => ThreadVerb::Restore,
        Verb::Read => ThreadVerb::Read,
        Verb::Spam => ThreadVerb::Spam,
        Verb::Inbox => ThreadVerb::Inbox,
        Verb::Move(_) => ThreadVerb::Move,
        _ => return None,
    })
}

fn eligible(item: &MessageDetail, verb: ThreadVerb, folder_id: Option<&str>) -> bool {
    let state = item.mailbox_state.as_str();
    match verb {
        ThreadVerb::Archive => matches!(state, "inbox" | "folder"),
        ThreadVerb::Trash => state != "trash",
        ThreadVerb::Restore => matches!(state, "trash" | "spam"),
        ThreadVerb::Read => !item.read,
        ThreadVerb::Spam => !matches!(state, "spam" | "trash"),
        ThreadVerb::Inbox => state != "inbox",
        ThreadVerb::Move => {
            matches!(state, "inbox" | "archive" | "folder")
                && folder_id.is_none_or(|f| item.folder_id.as_deref() != Some(f))
        }
    }
}

async fn call(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    verb: &Verb,
) -> Result<MessageState, ApiError> {
    let api = core.api();
    let state = |c| messages::set_state(api, account_id, id, c);
    match verb {
        Verb::Read => state(StateCall::Read).await,
        Verb::Unread => state(StateCall::Unread).await,
        Verb::Star => state(StateCall::Star).await,
        Verb::Unstar => state(StateCall::Unstar).await,
        Verb::Archive => state(StateCall::Archive).await,
        Verb::Trash => state(StateCall::Trash).await,
        Verb::Spam => state(StateCall::Spam).await,
        Verb::Restore => state(StateCall::Restore).await,
        Verb::Unsnooze => state(StateCall::Unsnooze).await,
        Verb::Inbox => messages::move_to_inbox(api, account_id, id).await,
        Verb::Move(folder_id) => messages::move_to_folder(api, account_id, id, folder_id).await,
        Verb::Snooze(until) => messages::snooze(api, account_id, id, until).await,
    }
}

async fn thread_items(
    core: &Arc<Core>,
    account_id: &str,
    latest: &str,
    root: Option<&str>,
) -> Result<Vec<MessageDetail>, ApiError> {
    match messages::thread(core.api(), account_id, latest).await {
        Ok(thread) => Ok(thread.items),
        Err(err) => match root.filter(|r| *r != latest) {
            Some(root) => Ok(messages::thread(core.api(), account_id, root).await?.items),
            None => Err(err),
        },
    }
}

async fn thread_targets(
    core: &Arc<Core>,
    account_id: &str,
    latest: &str,
    root: Option<&str>,
    verb: Option<(ThreadVerb, Option<&str>)>,
) -> Result<Vec<String>, ApiError> {
    let items = thread_items(core, account_id, latest, root).await?;
    Ok(items
        .into_iter()
        .filter(|item| verb.is_none_or(|(v, f)| eligible(item, v, f)))
        .map(|item| item.id)
        .collect())
}

fn remember(core: &Arc<Core>, account_id: &str, state: &MessageState) {
    let update = StateUpdate {
        id: state.id.clone(),
        mailbox_state: state.mailbox_state.clone(),
        folder_id: state.folder_id.clone(),
        returns_to_archive: state.returns_to_archive,
        starred: state.starred,
        read: state.read,
        snoozed_until: state.snoozed_until.clone(),
    };
    let worker = core.clone();
    let account = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        let _ = worker.mirror().with_conn(&account, |conn| {
            thelemail_store::view::apply_state(conn, &update).map_err(|e| e.to_string())
        });
    });
}

fn remember_labels(core: &Arc<Core>, account_id: &str, id: &str, labels: Vec<String>) {
    let worker = core.clone();
    let account = account_id.to_owned();
    let id = id.to_owned();
    tokio::task::spawn_blocking(move || {
        let _ = worker.mirror().with_conn(&account, |conn| {
            thelemail_store::view::apply_labels(conn, &id, &labels).map_err(|e| e.to_string())
        });
    });
}

fn apply_server_state(core: &Arc<Core>, account_id: &str, state: &MessageState) {
    if let Some(row) = core.mailbox().find_any(account_id, &state.id) {
        patch(
            core,
            account_id,
            &state.id,
            &Patch::from_state(state, row.direction),
        );
    }
    remember(core, account_id, state);
}

fn undo_for(row: &MailRow, verb: &Verb) -> Option<Undo> {
    match verb {
        Verb::Archive | Verb::Trash | Verb::Spam | Verb::Inbox | Verb::Move(_) => {
            Some(Undo::Return {
                id: row.id.clone(),
                previous: row.folder.clone(),
            })
        }
        Verb::Snooze(_) => Some(Undo::Unsnooze { id: row.id.clone() }),
        _ => None,
    }
}

pub async fn act(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    verb: Verb,
) -> Result<Option<Undo>, ActionError> {
    let Some(current) = core.mailbox().find_any(account_id, id) else {
        return Ok(None);
    };
    if let Verb::Move(folder_id) = &verb
        && current.folder == MailFolder::Folder(folder_id.clone())
    {
        return Ok(None);
    }
    let undo = undo_for(&current, &verb);
    let threaded = core.mailbox().thread_size(account_id, id) > 1;
    let result = match thread_verb(&verb).filter(|_| threaded) {
        Some(tv) => act_on_thread(core, account_id, &current, &verb, tv).await,
        None => act_on_message(core, account_id, &current, &verb).await,
    };
    if matches!(verb, Verb::Snooze(_) | Verb::Unsnooze) {
        refresh_loaded(core, account_id).await;
    }
    result.map(|()| undo)
}

async fn act_on_message(
    core: &Arc<Core>,
    account_id: &str,
    current: &MailRow,
    verb: &Verb,
) -> Result<(), ActionError> {
    let wanted = optimistic(core, account_id, current, verb);
    let snapshot = current.snapshot(&wanted);
    patch(core, account_id, &current.id, &wanted);
    let chain = core
        .mailbox()
        .with_book(account_id, |b| b.chain(&current.id));
    let _turn = chain.lock().await;
    match call(core, account_id, &current.id, verb).await {
        Ok(state) => {
            apply_server_state(core, account_id, &state);
            crate::counts::refresh(core, account_id);
            Ok(())
        }
        Err(err) => {
            patch(core, account_id, &current.id, &snapshot);
            Err(ActionError::Failed(err))
        }
    }
}

async fn act_on_thread(
    core: &Arc<Core>,
    account_id: &str,
    current: &MailRow,
    verb: &Verb,
    thread_verb: ThreadVerb,
) -> Result<(), ActionError> {
    let wanted = optimistic(core, account_id, current, verb);
    let members = core.mailbox().thread_members(account_id, &current.id);
    let mut snapshots = Vec::with_capacity(members.len());
    for member in &members {
        let p = member_patch(member, &wanted);
        snapshots.push((member.id.clone(), member.snapshot(&p)));
        patch(core, account_id, &member.id, &p);
    }
    let chain = core
        .mailbox()
        .with_book(account_id, |b| b.chain(&current.id));
    let _turn = chain.lock().await;
    let folder_id = match verb {
        Verb::Move(f) => Some(f.as_str()),
        _ => None,
    };
    let targets = match thread_targets(
        core,
        account_id,
        &current.id,
        current.thread_root_id.as_deref(),
        Some((thread_verb, folder_id)),
    )
    .await
    {
        Ok(targets) => targets,
        Err(err) => {
            for (id, snapshot) in &snapshots {
                patch(core, account_id, id, snapshot);
            }
            return Err(ActionError::Failed(err));
        }
    };
    let results = join_all(targets.iter().map(|id| call(core, account_id, id, verb))).await;
    let mut failed = 0;
    for result in &results {
        match result {
            Ok(state) => remember(core, account_id, state),
            Err(_) => failed += 1,
        }
    }
    if failed > 0 {
        refresh_loaded(core, account_id).await;
    }
    crate::counts::refresh(core, account_id);
    if failed > 0 {
        Err(ActionError::Partial {
            failed,
            total: targets.len(),
        })
    } else {
        Ok(())
    }
}

pub async fn undo(core: &Arc<Core>, account_id: &str, undo: Undo) -> Result<(), ActionError> {
    match undo {
        Undo::Unsnooze { id } => act(core, account_id, &id, Verb::Unsnooze).await.map(drop),
        Undo::Return { id, previous } => {
            let Some(current) = core.mailbox().find_any(account_id, &id) else {
                return Ok(());
            };
            let in_bin =
                current.folder.is(SystemFolder::Trash) || current.folder.is(SystemFolder::Spam);
            let verb = match &previous {
                _ if in_bin => Verb::Restore,
                MailFolder::System(SystemFolder::Inbox | SystemFolder::Sent) => Verb::Inbox,
                MailFolder::System(SystemFolder::Archive) => Verb::Archive,
                MailFolder::System(SystemFolder::Trash) => Verb::Trash,
                MailFolder::System(SystemFolder::Spam) => Verb::Spam,
                MailFolder::Folder(f) => Verb::Move(f.clone()),
                _ => return Ok(()),
            };
            act(core, account_id, &id, verb).await.map(drop)
        }
    }
}

pub async fn act_many(
    core: &Arc<Core>,
    account_id: &str,
    ids: &[String],
    verb: Verb,
) -> BulkOutcome {
    let jobs: Vec<_> = ids
        .iter()
        .cloned()
        .map(|id| {
            let verb = verb.clone();
            async move { act(core, account_id, &id, verb).await }
        })
        .collect();
    let results: Vec<_> = stream::iter(jobs).buffered(BULK_PARALLEL).collect().await;
    let mut out = BulkOutcome::default();
    for result in results {
        match result {
            Ok(undo) => {
                out.ok += 1;
                out.undo.extend(undo);
            }
            Err(_) => out.failed += 1,
        }
    }
    out
}

pub fn returns(core: &Core, account_id: &str, ids: &[String]) -> Vec<Undo> {
    ids.iter()
        .filter_map(|id| core.mailbox().find_any(account_id, id))
        .map(|row| Undo::Return {
            id: row.id,
            previous: row.folder,
        })
        .collect()
}

pub async fn undo_many(
    core: &Arc<Core>,
    account_id: &str,
    undos: Vec<Undo>,
) -> Result<(), ActionError> {
    let mut restore: Vec<String> = Vec::new();
    let mut verbs: Vec<(String, Verb)> = Vec::new();
    let mut moves: Vec<(MoveTarget, Vec<String>)> = Vec::new();
    for undo in undos {
        let (id, previous) = match undo {
            Undo::Unsnooze { id } => {
                verbs.push((id, Verb::Unsnooze));
                continue;
            }
            Undo::Return { id, previous } => (id, previous),
        };
        let Some(current) = core.mailbox().find_any(account_id, &id) else {
            continue;
        };
        if current.folder == previous {
            continue;
        }
        if current.folder.is(SystemFolder::Trash) || current.folder.is(SystemFolder::Spam) {
            restore.push(id);
            continue;
        }
        let target = match previous {
            MailFolder::System(SystemFolder::Inbox | SystemFolder::Sent) => MoveTarget::Inbox,
            MailFolder::System(SystemFolder::Archive) => MoveTarget::Archive,
            MailFolder::Folder(f) => MoveTarget::Folder(f),
            MailFolder::System(SystemFolder::Trash) => {
                verbs.push((id, Verb::Trash));
                continue;
            }
            MailFolder::System(SystemFolder::Spam) => {
                verbs.push((id, Verb::Spam));
                continue;
            }
            _ => continue,
        };
        match moves.iter_mut().find(|(t, _)| *t == target) {
            Some((_, ids)) => ids.push(id),
            None => moves.push((target, vec![id])),
        }
    }
    let mut total = restore.len() + verbs.len();
    let mut failed = act_many(core, account_id, &restore, Verb::Restore)
        .await
        .failed;
    for (target, ids) in moves {
        total += ids.len();
        failed += move_many(core, account_id, &ids, target, true).await.failed;
    }
    for (id, verb) in verbs {
        if act(core, account_id, &id, verb).await.is_err() {
            failed += 1;
        }
    }
    match failed {
        0 => Ok(()),
        _ => Err(ActionError::Partial { failed, total }),
    }
}

fn move_patch(row: &MailRow, target: &MoveTarget) -> Patch {
    match target {
        MoveTarget::Folder(id) => Patch {
            folder: Some(MailFolder::Folder(id.clone())),
            folder_id: Some(Some(id.clone())),
            ..Patch::default()
        },
        MoveTarget::Archive => Patch {
            folder: Some(MailFolder::System(SystemFolder::Archive)),
            folder_id: Some(None),
            ..Patch::default()
        },
        MoveTarget::Inbox => Patch {
            folder: Some(by_direction(row.direction)),
            folder_id: Some(None),
            returns_to_archive: Some(false),
            ..Patch::default()
        },
    }
}

pub async fn move_many(
    core: &Arc<Core>,
    account_id: &str,
    ids: &[String],
    target: MoveTarget,
    conversation: bool,
) -> MoveOutcome {
    struct Plan {
        id: String,
        root: Option<String>,
        thread: bool,
    }
    let mut plan = Vec::new();
    let mut snapshots: Vec<(String, Patch)> = Vec::new();
    for id in ids {
        let row = core.mailbox().find_any(account_id, id);
        let thread = conversation && core.mailbox().thread_size(account_id, id) > 1;
        let members = match &row {
            Some(row) if thread => {
                let members = core.mailbox().thread_members(account_id, id);
                if members.is_empty() {
                    vec![row.clone()]
                } else {
                    members
                }
            }
            Some(row) => vec![row.clone()],
            None => Vec::new(),
        };
        for member in &members {
            let p = member_patch(member, &move_patch(member, &target));
            snapshots.push((member.id.clone(), member.snapshot(&p)));
            patch(core, account_id, &member.id, &p);
        }
        plan.push(Plan {
            id: id.clone(),
            root: row.and_then(|r| r.thread_root_id),
            thread,
        });
    }
    let (destination, folder_id) = match &target {
        MoveTarget::Inbox => (Destination::Inbox, None),
        MoveTarget::Archive => (Destination::Archive, None),
        MoveTarget::Folder(id) => (Destination::Folder, Some(id.as_str())),
    };
    let groups = join_all(plan.iter().map(|p| async {
        if p.thread {
            thread_targets(
                core,
                account_id,
                &p.id,
                p.root.as_deref(),
                Some((ThreadVerb::Move, folder_id)),
            )
            .await
        } else {
            Ok(vec![p.id.clone()])
        }
    }))
    .await;
    let outcome = async {
        let groups: Vec<Vec<String>> = groups.into_iter().collect::<Result<_, _>>()?;
        let mut all: Vec<String> = Vec::new();
        for id in groups.iter().flatten() {
            if !all.contains(id) {
                all.push(id.clone());
            }
        }
        let mut failed_ids: HashSet<String> = HashSet::new();
        for part in all.chunks(MESSAGES_PER_BATCH) {
            let resp =
                messages::batch_move(core.api(), account_id, part, destination, folder_id).await?;
            for result in resp.results {
                match (result.outcome, result.state) {
                    (BatchOutcome::Ok, Some(state)) => apply_server_state(core, account_id, &state),
                    _ => {
                        failed_ids.insert(result.message_id);
                    }
                }
            }
        }
        Ok::<_, ApiError>(
            groups
                .iter()
                .filter(|g| g.iter().any(|id| failed_ids.contains(id)))
                .count(),
        )
    }
    .await;
    for p in &plan {
        if let Some(root) = &p.root {
            super::touch_thread(core, account_id, root);
        }
    }
    crate::counts::refresh(core, account_id);
    match outcome {
        Ok(failed) => {
            if failed > 0 {
                refresh_loaded(core, account_id).await;
            }
            MoveOutcome {
                ok: plan.len() - failed,
                failed,
            }
        }
        Err(_) => {
            for (id, snapshot) in &snapshots {
                patch(core, account_id, id, snapshot);
            }
            refresh_loaded(core, account_id).await;
            MoveOutcome {
                ok: 0,
                failed: plan.len(),
            }
        }
    }
}

fn with_label_changes(labels: &[String], add: &[String], remove: &HashSet<&String>) -> Vec<String> {
    let mut out: Vec<String> = labels
        .iter()
        .filter(|l| !remove.contains(l))
        .cloned()
        .collect();
    for id in add {
        if !out.contains(id) {
            out.push(id.clone());
        }
    }
    out
}

fn counts_after(
    row: &MailRow,
    add: &[String],
    remove: &HashSet<&String>,
) -> Option<BTreeMap<String, u64>> {
    let counts = row.label_counts.as_ref()?;
    let mut next: BTreeMap<String, u64> = counts
        .iter()
        .filter(|(id, _)| !remove.contains(id))
        .map(|(id, n)| (id.clone(), *n))
        .collect();
    for id in add {
        next.insert(id.clone(), row.thread_count.unwrap_or(1));
    }
    Some(next)
}

pub async fn label(
    core: &Arc<Core>,
    account_id: &str,
    ids: &[String],
    add: &[String],
    remove: &[String],
    conversation: bool,
) -> Result<LabelOutcome, ActionError> {
    if add.is_empty() && remove.is_empty() {
        return Ok(LabelOutcome::Ok);
    }
    let drop: HashSet<&String> = remove.iter().collect();
    let mut local: Vec<MailRow> = Vec::new();
    for id in ids {
        let rows = if conversation {
            core.mailbox().thread_members(account_id, id)
        } else {
            core.mailbox().find(account_id, id).into_iter().collect()
        };
        for row in rows {
            if !local.iter().any(|r| r.id == row.id) {
                local.push(row);
            }
        }
    }
    let mut snapshots = Vec::new();
    for row in &local {
        let mut p = Patch {
            labels: Some(with_label_changes(&row.labels, add, &drop)),
            ..Patch::default()
        };
        if conversation && ids.contains(&row.id) {
            p.label_counts = Some(counts_after(row, add, &drop));
        }
        snapshots.push((row.id.clone(), row.snapshot(&p)));
        patch(core, account_id, &row.id, &p);
    }
    let threaded: Vec<&String> = if conversation {
        ids.iter()
            .filter(|id| core.mailbox().thread_size(account_id, id) > 1)
            .collect()
    } else {
        Vec::new()
    };
    let sent = async {
        let mut targets: Vec<String> = if conversation {
            local.iter().map(|r| r.id.clone()).collect()
        } else {
            ids.to_vec()
        };
        let fetched = join_all(threaded.iter().map(|id| async {
            match core.mailbox().find(account_id, id) {
                Some(row) => {
                    thread_targets(
                        core,
                        account_id,
                        &row.id,
                        row.thread_root_id.as_deref(),
                        None,
                    )
                    .await
                }
                None => Ok(Vec::new()),
            }
        }))
        .await;
        for list in fetched {
            for id in list? {
                if !targets.contains(&id) {
                    targets.push(id);
                }
            }
        }
        let add_parts: Vec<&[String]> = add.chunks(LABELS_PER_BATCH).collect();
        let remove_parts: Vec<&[String]> = remove.chunks(LABELS_PER_BATCH).collect();
        let rounds = add_parts.len().max(remove_parts.len());
        let mut limited = 0;
        let mut missing: HashSet<String> = HashSet::new();
        for part in targets.chunks(MESSAGES_PER_BATCH) {
            for round in 0..rounds {
                let resp = messages::batch_labels(
                    core.api(),
                    account_id,
                    part,
                    add_parts.get(round).copied().unwrap_or_default(),
                    remove_parts.get(round).copied().unwrap_or_default(),
                )
                .await?;
                for result in resp.results {
                    match result.outcome {
                        BatchOutcome::TooManyLabels => limited += 1,
                        BatchOutcome::NotFound => {
                            missing.insert(result.message_id.clone());
                        }
                        _ => {}
                    }
                    if let Some(labels) = result.label_ids {
                        if core
                            .mailbox()
                            .find(account_id, &result.message_id)
                            .is_some()
                        {
                            patch(
                                core,
                                account_id,
                                &result.message_id,
                                &Patch {
                                    labels: Some(labels.clone()),
                                    ..Patch::default()
                                },
                            );
                        }
                        remember_labels(core, account_id, &result.message_id, labels);
                    }
                }
            }
        }
        Ok::<_, ApiError>((limited, missing.len()))
    }
    .await;
    match sent {
        Ok((limited, missing)) => {
            if !threaded.is_empty() || limited > 0 || missing > 0 {
                refresh_loaded(core, account_id).await;
            }
            if limited > 0 {
                Ok(LabelOutcome::TooManyLabels)
            } else if missing > 0 {
                Ok(LabelOutcome::Missing(missing))
            } else {
                Ok(LabelOutcome::Ok)
            }
        }
        Err(err) => {
            for (id, snapshot) in &snapshots {
                patch(core, account_id, id, snapshot);
            }
            refresh_loaded(core, account_id).await;
            Err(ActionError::Failed(err))
        }
    }
}

pub async fn delete_forever(core: &Arc<Core>, account_id: &str, ids: &[String]) -> MoveOutcome {
    let results = join_all(
        ids.iter()
            .map(|id| messages::delete(core.api(), account_id, id)),
    )
    .await;
    let mut failed = 0;
    for (id, result) in ids.iter().zip(&results) {
        match result {
            Ok(()) => {
                core.mailbox().with_book(account_id, |b| b.remove(id));
                let worker = core.clone();
                let account = account_id.to_owned();
                let id = id.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = worker.mirror().with_conn(&account, |conn| {
                        thelemail_store::view::forget(conn, &id).map_err(|e| e.to_string())
                    });
                });
            }
            Err(_) => failed += 1,
        }
    }
    changed(core, account_id);
    refresh_loaded(core, account_id).await;
    crate::counts::refresh(core, account_id);
    MoveOutcome {
        ok: ids.len() - failed,
        failed,
    }
}
