use std::collections::HashMap;
use std::sync::Arc;

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::collections::{self, CollectionKind, CollectionList, CollectionRecord};
use crate::{Core, CoreEvent};

#[derive(Default)]
pub struct Collections {
    store: Store<CollectionList>,
}

impl Collections {
    pub fn get(&self, account_id: &str) -> Resource<CollectionList, ApiError> {
        self.store.get(account_id)
    }

    pub fn is_loaded(&self, account_id: &str) -> bool {
        self.store.is_loaded(account_id)
    }

    pub(crate) fn is_started(&self, account_id: &str) -> bool {
        self.store.is_started(account_id)
    }

    pub fn forget(&self, account_id: &str) {
        self.store.forget(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
    }

    pub(crate) fn live(&self, account_id: &str) -> Vec<CollectionRecord> {
        self.store
            .data(account_id)
            .map(|list| {
                list.collections
                    .into_iter()
                    .filter(|c| !c.deleted)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn subtree(&self, account_id: &str, id: &str) -> Vec<String> {
        subtree_ids(&self.live(account_id), id)
    }

    pub fn has_children(&self, account_id: &str, id: &str) -> bool {
        self.live(account_id)
            .iter()
            .any(|c| c.parent_id.as_deref() == Some(id))
    }

    pub fn folder_exists(&self, account_id: &str, id: &str) -> bool {
        self.live(account_id)
            .iter()
            .any(|c| c.id == id && c.kind == CollectionKind::Folder)
    }
}

pub fn subtree_ids(nodes: &[CollectionRecord], id: &str) -> Vec<String> {
    let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
    for node in nodes {
        if let Some(parent) = node.parent_id.as_deref() {
            children.entry(parent).or_default().push(&node.id);
        }
    }
    let mut out = vec![id.to_owned()];
    let mut i = 0;
    while i < out.len() {
        if let Some(kids) = children.get(out[i].as_str()) {
            for kid in kids {
                if !out.iter().any(|seen| seen == kid) {
                    out.push((*kid).to_owned());
                }
            }
        }
        i += 1;
    }
    out
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .collections()
        .store
        .load(account_id, || collections::list(core.api(), account_id))
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::CollectionsChanged {
            account_id: account_id.to_owned(),
        });
    }
}

pub async fn ensure(core: &Arc<Core>, account_id: &str) {
    if !core.collections().is_loaded(account_id) {
        load(core, account_id).await;
    }
}

pub fn refresh(core: &Arc<Core>, account_id: &str) {
    if !core.collections().is_started(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move { load(&core, &account_id).await });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>) -> CollectionRecord {
        CollectionRecord {
            id: id.to_owned(),
            kind: CollectionKind::Folder,
            parent_id: parent.map(str::to_owned),
            deleted: false,
        }
    }

    #[test]
    fn a_subtree_walks_every_descendant_once() {
        let nodes = [
            node("a", None),
            node("b", Some("a")),
            node("c", Some("b")),
            node("d", Some("a")),
            node("e", None),
        ];
        assert_eq!(subtree_ids(&nodes, "a"), ["a", "b", "d", "c"]);
        assert_eq!(subtree_ids(&nodes, "e"), ["e"]);
        assert_eq!(subtree_ids(&nodes, "zz"), ["zz"]);
    }

    #[test]
    fn a_parent_cycle_ends() {
        let nodes = [node("a", Some("b")), node("b", Some("a"))];
        assert_eq!(subtree_ids(&nodes, "a"), ["a", "b"]);
    }
}
