pub mod picker;
pub mod tree;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::collections::{self, CollectionKind, CollectionList, CollectionRecord};
use crate::{Core, CoreEvent};

type Opened = HashMap<String, (String, Option<tree::Meta>)>;

#[derive(Default)]
pub struct Collections {
    store: Store<CollectionList>,
    opened: Mutex<HashMap<String, Opened>>,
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
        self.opened.lock().expect("opened").remove(account_id);
    }

    pub fn forget_all(&self) {
        self.store.forget_all();
        self.opened.lock().expect("opened").clear();
    }

    pub fn entries(
        &self,
        account_id: &str,
        kind: CollectionKind,
    ) -> Option<Vec<tree::CollectionEntry>> {
        self.store.data(account_id)?;
        let opened = self.opened.lock().expect("opened");
        let names = opened.get(account_id);
        let nodes: Vec<tree::CollectionNode> = self
            .live(account_id)
            .into_iter()
            .filter(|c| c.kind == kind)
            .map(|c| {
                let meta = names
                    .and_then(|n| n.get(&c.id))
                    .filter(|(sealed, _)| *sealed == c.sealed_meta)
                    .and_then(|(_, meta)| meta.clone());
                tree::CollectionNode {
                    sealed: meta.is_none(),
                    name: meta.as_ref().map(|m| m.name.clone()).unwrap_or_default(),
                    color: meta.as_ref().and_then(|m| m.color.clone()),
                    favorite: meta.as_ref().is_some_and(|m| m.favorite),
                    id: c.id,
                    kind: c.kind,
                    parent_id: c.parent_id,
                    position: c.position,
                }
            })
            .collect();
        Some(tree::order_tree(&nodes))
    }

    fn unopened(&self, account_id: &str) -> Vec<(String, String)> {
        let opened = self.opened.lock().expect("opened");
        let names = opened.get(account_id);
        self.live(account_id)
            .into_iter()
            .filter(|c| {
                names
                    .and_then(|n| n.get(&c.id))
                    .is_none_or(|(sealed, meta)| *sealed != c.sealed_meta || meta.is_none())
            })
            .map(|c| (c.id, c.sealed_meta))
            .collect()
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
    let opened = open_names(core, account_id).await;
    if opened || matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::CollectionsChanged {
            account_id: account_id.to_owned(),
        });
    }
}

pub fn reopen(core: &Arc<Core>, account_id: &str) {
    if !core.collections().is_loaded(account_id) {
        return;
    }
    let core = core.clone();
    let account_id = account_id.to_owned();
    tokio::spawn(async move {
        if open_names(&core, &account_id).await {
            core.emit(CoreEvent::CollectionsChanged { account_id });
        }
    });
}

async fn open_names(core: &Arc<Core>, account_id: &str) -> bool {
    let pending = core.collections().unopened(account_id);
    if pending.is_empty() {
        return false;
    }
    let worker = core.clone();
    let account = account_id.to_owned();
    let Ok(metas) = tokio::task::spawn_blocking(move || {
        pending
            .into_iter()
            .map(|(id, sealed)| {
                let meta = tree::open_meta(worker.keystore(), &account, &sealed);
                (id, (sealed, meta))
            })
            .collect::<Vec<_>>()
    })
    .await
    else {
        return false;
    };
    let mut opened = core.collections().opened.lock().expect("opened");
    let names = opened.entry(account_id.to_owned()).or_default();
    let mut changed = false;
    for (id, value) in metas {
        if names.get(&id) != Some(&value) {
            names.insert(id, value);
            changed = true;
        }
    }
    changed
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
            position: 0.0,
            rev: 1,
            sealed_meta: String::new(),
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
