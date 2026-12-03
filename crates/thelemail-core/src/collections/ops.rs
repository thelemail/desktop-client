use std::future::Future;
use std::sync::Arc;

use super::rules::{MoveProblem, NameProblem, js_trim, move_problem, name_problem};
use super::seal::{self, Meta, SealError, SealedMeta};
use super::tree::{CollectionNode, POSITION_STEP, next_position};
use super::{node_from, settle};
use crate::Core;
use crate::api::ApiError;
use crate::api::collections::{
    self as api, CollectionKind, CollectionRecord, CreateBody, Destination, MetaBody, OrderBody,
    OrderItem, ParentRef, UpdateBody,
};
use crate::keystore::OwnKeyBlock;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CollectionError {
    #[error("name: {0:?}")]
    Name(NameProblem),
    #[error("move: {0:?}")]
    Move(MoveProblem),
    #[error("has children")]
    HasChildren,
    #[error("limit reached")]
    Limit,
    #[error("changed elsewhere")]
    ChangedElsewhere,
    #[error("locked")]
    Locked,
    #[error("own key unconfirmed")]
    Unconfirmed(OwnKeyBlock),
    #[error("not editable")]
    Unavailable,
    #[error("seal failed")]
    Sealing,
    #[error(transparent)]
    Api(ApiError),
}

impl From<SealError> for CollectionError {
    fn from(err: SealError) -> Self {
        match err {
            SealError::Locked => Self::Locked,
            SealError::Failed => Self::Sealing,
            SealError::Unconfirmed(block) => Self::Unconfirmed(block),
        }
    }
}

impl From<ApiError> for CollectionError {
    fn from(err: ApiError) -> Self {
        let message = match &err {
            ApiError::NotFound(_) => return Self::Move(MoveProblem::Missing),
            ApiError::Conflict(body) | ApiError::Validation { body, .. } => body
                .as_ref()
                .map(|b| b.message.to_lowercase())
                .unwrap_or_default(),
            _ => return Self::Api(err),
        };
        if message == "invalid parent" {
            return Self::Move(MoveProblem::Missing);
        }
        if !matches!(err, ApiError::Conflict(_)) {
            return Self::Api(err);
        }
        if message.contains("inside itself") {
            Self::Move(MoveProblem::Inside)
        } else if message.contains("levels deep") {
            Self::Move(MoveProblem::TooDeep)
        } else if message.contains("what's inside") {
            Self::HasChildren
        } else if message.contains("limit") {
            Self::Limit
        } else if message.contains("another device") {
            Self::ChangedElsewhere
        } else {
            Self::Api(err)
        }
    }
}

fn conflict(err: &ApiError) -> bool {
    matches!(err, ApiError::Conflict(_))
}

fn meta_body(sealed: SealedMeta) -> MetaBody {
    MetaBody {
        sealed_meta: sealed.sealed_meta,
        meta_key_fingerprint: sealed.fingerprint,
        meta_schema_version: sealed.schema_version,
    }
}

pub(crate) fn nodes_of(
    core: &Core,
    account_id: &str,
    kind: &CollectionKind,
) -> Vec<CollectionNode> {
    core.collections().nodes(account_id, kind.clone())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub name: Option<String>,
    pub color: Option<Option<String>>,
    pub favorite: Option<bool>,
}

pub async fn create(
    core: &Arc<Core>,
    account_id: &str,
    kind: CollectionKind,
    parent_id: Option<String>,
    name: &str,
    color: Option<String>,
) -> Result<String, CollectionError> {
    create_with(core, account_id, kind, parent_id, name, color, |meta| {
        seal::seal_meta(core, account_id, meta)
    })
    .await
}

pub(crate) async fn create_with<F, Fut>(
    core: &Arc<Core>,
    account_id: &str,
    kind: CollectionKind,
    parent_id: Option<String>,
    name: &str,
    color: Option<String>,
    seal: F,
) -> Result<String, CollectionError>
where
    F: FnOnce(Meta) -> Fut,
    Fut: Future<Output = Result<SealedMeta, SealError>>,
{
    let name = js_trim(name).to_owned();
    let nodes = nodes_of(core, account_id, &kind);
    if let Some(problem) = name_problem(&nodes, &kind, parent_id.as_deref(), &name, None) {
        return Err(CollectionError::Name(problem));
    }
    let meta = Meta {
        name,
        color,
        favorite: false,
    };
    let sealed = seal(meta.clone()).await?;
    let body = CreateBody {
        kind,
        position: next_position(&nodes, parent_id.as_deref()),
        parent_id,
        meta: meta_body(sealed),
    };
    let record = api::create(core.api(), account_id, &body).await?;
    let id = record.id.clone();
    core.collections().put(account_id, record, Some(meta));
    settle(core, account_id).await;
    Ok(id)
}

pub async fn set_favorite(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    favorite: bool,
) -> Result<(), CollectionError> {
    edit(
        core,
        account_id,
        id,
        Edit {
            favorite: Some(favorite),
            ..Edit::default()
        },
    )
    .await
}

pub async fn edit(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    change: Edit,
) -> Result<(), CollectionError> {
    edit_with(core, account_id, id, change, |meta| {
        seal::seal_meta(core, account_id, meta)
    })
    .await
}

pub(crate) async fn edit_with<F, Fut>(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    change: Edit,
    seal: F,
) -> Result<(), CollectionError>
where
    F: Fn(Meta) -> Fut,
    Fut: Future<Output = Result<SealedMeta, SealError>>,
{
    let name = change.name.as_deref().map(js_trim).map(str::to_owned);
    let mut retried = false;
    loop {
        let collections = core.collections();
        let record = collections
            .record(account_id, id)
            .ok_or(CollectionError::Unavailable)?;
        let before = collections
            .meta(account_id, &record)
            .ok_or(CollectionError::Unavailable)?;
        if let Some(name) = name.as_deref().filter(|n| *n != before.name) {
            let nodes = nodes_of(core, account_id, &record.kind);
            if let Some(problem) = name_problem(
                &nodes,
                &record.kind,
                record.parent_id.as_deref(),
                name,
                Some(id),
            ) {
                return Err(CollectionError::Name(problem));
            }
        }
        let next = Meta {
            name: name.clone().unwrap_or_else(|| before.name.clone()),
            color: change.color.clone().unwrap_or_else(|| before.color.clone()),
            favorite: change.favorite.unwrap_or(before.favorite),
        };
        if next == before {
            return Ok(());
        }
        collections.put(account_id, record.clone(), Some(next.clone()));
        settle_view(core, account_id);
        let result = match seal(next.clone()).await {
            Ok(sealed) => api::update(
                core.api(),
                account_id,
                id,
                &UpdateBody {
                    meta: Some(meta_body(sealed)),
                    base_rev: record.rev,
                    ..UpdateBody::default()
                },
            )
            .await
            .map_err(Failure::Api),
            Err(err) => Err(Failure::Seal(err)),
        };
        match result {
            Ok(fresh) => {
                collections.put(account_id, fresh, Some(next));
                settle(core, account_id).await;
                return Ok(());
            }
            Err(err) => {
                if collections
                    .record(account_id, id)
                    .is_some_and(|c| c.rev == record.rev)
                {
                    collections.put(account_id, record, Some(before));
                    settle_view(core, account_id);
                }
                match err {
                    Failure::Seal(err) => return Err(err.into()),
                    Failure::Api(err) if !retried && conflict(&err) => {
                        retried = true;
                        super::load(core, account_id).await;
                    }
                    Failure::Api(err) => return Err(err.into()),
                }
            }
        }
    }
}

enum Failure {
    Seal(SealError),
    Api(ApiError),
}

fn settle_view(core: &Core, account_id: &str) {
    core.emit(crate::CoreEvent::CollectionsChanged {
        account_id: account_id.to_owned(),
    });
}

fn slot_between(siblings: &[CollectionNode], index: usize) -> Option<f64> {
    let prev = index.checked_sub(1).map(|i| siblings[i].position);
    let next = siblings.get(index).map(|n| n.position);
    match (prev, next) {
        (_, None) => None,
        (None, Some(next)) => (next >= 2.0).then(|| (next / 2.0).floor()),
        (Some(prev), Some(next)) => {
            (next - prev >= 2.0).then(|| prev + ((next - prev) / 2.0).floor())
        }
    }
}

pub async fn move_to(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    parent_id: Option<String>,
    index: Option<usize>,
) -> Result<(), CollectionError> {
    let mut retried = false;
    loop {
        let collections = core.collections();
        let record = collections
            .record(account_id, id)
            .ok_or(CollectionError::Unavailable)?;
        let meta = collections
            .meta(account_id, &record)
            .ok_or(CollectionError::Unavailable)?;
        if record.parent_id == parent_id {
            return Ok(());
        }
        let nodes = nodes_of(core, account_id, &record.kind);
        if let Some(problem) = move_problem(&nodes, id, parent_id.as_deref()) {
            return Err(CollectionError::Move(problem));
        }
        let others: Vec<CollectionNode> = nodes.iter().filter(|n| n.id != id).cloned().collect();
        let siblings = super::tree::order_tree(
            &others
                .iter()
                .filter(|n| n.parent_id == parent_id)
                .cloned()
                .collect::<Vec<_>>(),
        )
        .into_iter()
        .filter(|e| e.depth == 0)
        .map(|e| e.node)
        .collect::<Vec<_>>();
        let index = index.filter(|i| *i < siblings.len());
        let slot = index.and_then(|i| slot_between(&siblings, i));
        let position = slot.unwrap_or_else(|| next_position(&others, parent_id.as_deref()));
        let moved = CollectionRecord {
            parent_id: parent_id.clone(),
            position,
            ..record.clone()
        };
        collections.put(account_id, moved, None);
        settle_view(core, account_id);
        let result = api::update(
            core.api(),
            account_id,
            id,
            &UpdateBody {
                parent: Some(ParentRef {
                    id: parent_id.clone(),
                }),
                position: Some(position),
                base_rev: record.rev,
                ..UpdateBody::default()
            },
        )
        .await;
        match result {
            Ok(fresh) => {
                collections.put(account_id, fresh, Some(meta));
                settle(core, account_id).await;
                if let (Some(index), None) = (index, slot) {
                    let mut ids: Vec<String> = siblings.into_iter().map(|n| n.id).collect();
                    ids.insert(index, id.to_owned());
                    return reorder(core, account_id, record.kind, parent_id, &ids).await;
                }
                return Ok(());
            }
            Err(err) => {
                if collections
                    .record(account_id, id)
                    .is_some_and(|c| c.rev == record.rev)
                {
                    collections.put(account_id, record, None);
                    settle_view(core, account_id);
                }
                if !retried && conflict(&err) {
                    retried = true;
                    super::load(core, account_id).await;
                    continue;
                }
                return Err(err.into());
            }
        }
    }
}

pub async fn reorder(
    core: &Arc<Core>,
    account_id: &str,
    kind: CollectionKind,
    parent_id: Option<String>,
    ids: &[String],
) -> Result<(), CollectionError> {
    if ids.is_empty() {
        return Ok(());
    }
    let collections = core.collections();
    let before = collections
        .snapshot(account_id)
        .ok_or(CollectionError::Unavailable)?;
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let record = before
            .collections
            .iter()
            .find(|c| c.id == *id && c.kind == kind && !c.deleted)
            .ok_or(CollectionError::Unavailable)?;
        items.push(OrderItem {
            id: id.clone(),
            base_rev: record.rev,
        });
    }
    let mut ranked = before.clone();
    for c in &mut ranked.collections {
        if let Some(i) = ids.iter().position(|id| *id == c.id) {
            c.position = (i + 1) as f64 * POSITION_STEP;
        }
    }
    collections.restore_snapshot(account_id, ranked);
    settle_view(core, account_id);
    let body = OrderBody {
        kind,
        parent_id,
        items,
    };
    match api::reorder(core.api(), account_id, &body).await {
        Ok(fresh) => {
            for r in fresh.collections {
                if let Some(mut current) = collections.record(account_id, &r.id) {
                    current.position = r.position;
                    current.rev = r.rev;
                    collections.put(account_id, current, None);
                }
            }
            settle(core, account_id).await;
            Ok(())
        }
        Err(err) => {
            collections.restore_snapshot(account_id, before);
            settle_view(core, account_id);
            if conflict(&err) {
                super::load(core, account_id).await;
            }
            Err(err.into())
        }
    }
}

pub async fn remove(
    core: &Arc<Core>,
    account_id: &str,
    id: &str,
    destination: Option<Destination>,
) -> Result<(), CollectionError> {
    let mut retried = false;
    loop {
        let collections = core.collections();
        let Some(record) = collections.record(account_id, id) else {
            return Ok(());
        };
        if collections.has_children(account_id, id) {
            return Err(CollectionError::HasChildren);
        }
        let destination = match record.kind {
            CollectionKind::Folder => {
                let dest = destination.clone().ok_or(CollectionError::Unavailable)?;
                if let Destination::Folder(folder) = &dest
                    && (folder == id || !collections.folder_exists(account_id, folder))
                {
                    return Err(CollectionError::Move(MoveProblem::Missing));
                }
                Some(dest)
            }
            _ => None,
        };
        match api::delete(core.api(), account_id, id, record.rev, destination.as_ref()).await {
            Ok(_) => {
                collections.drop_record(account_id, id);
                settle(core, account_id).await;
                crate::counts::refresh(core, account_id);
                return Ok(());
            }
            Err(ApiError::NotFound(_)) => {
                super::load(core, account_id).await;
                return Ok(());
            }
            Err(err) if !retried && conflict(&err) => {
                retried = true;
                super::load(core, account_id).await;
            }
            Err(err) => return Err(err.into()),
        }
    }
}

pub fn node(core: &Core, account_id: &str, id: &str) -> Option<CollectionNode> {
    let collections = core.collections();
    let record = collections.record(account_id, id)?;
    let meta = collections.meta(account_id, &record);
    Some(node_from(record, meta.as_ref()))
}

#[cfg(test)]
mod tests;
