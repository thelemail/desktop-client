#[cfg(test)]
mod interop;
pub mod ops;
pub mod picker;
pub mod rules;
pub mod seal;
pub mod tree;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thelemail_state::Resource;
use thelemail_store::collections::{self as stored, CollectionRow};

use crate::account::Store;
use crate::account::store::Loaded;
use crate::api::ApiError;
use crate::api::collections::{self, CollectionKind, CollectionList, CollectionRecord};
use crate::{Core, CoreEvent};

type Opened = HashMap<String, (String, Option<seal::Meta>)>;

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
        Some(tree::order_tree(&self.nodes(account_id, kind)))
    }

    pub(crate) fn nodes(
        &self,
        account_id: &str,
        kind: CollectionKind,
    ) -> Vec<tree::CollectionNode> {
        let opened = self.opened.lock().expect("opened");
        let names = opened.get(account_id);
        self.live(account_id)
            .into_iter()
            .filter(|c| c.kind == kind)
            .map(|c| {
                let meta = names
                    .and_then(|n| n.get(&c.id))
                    .filter(|(sealed, _)| *sealed == c.sealed_meta)
                    .and_then(|(_, meta)| meta.clone());
                node_from(c, meta.as_ref())
            })
            .collect()
    }

    pub(crate) fn record(&self, account_id: &str, id: &str) -> Option<CollectionRecord> {
        self.live(account_id).into_iter().find(|c| c.id == id)
    }

    pub(crate) fn meta(&self, account_id: &str, record: &CollectionRecord) -> Option<seal::Meta> {
        self.opened
            .lock()
            .expect("opened")
            .get(account_id)
            .and_then(|n| n.get(&record.id))
            .filter(|(sealed, _)| *sealed == record.sealed_meta)
            .and_then(|(_, meta)| meta.clone())
    }

    pub(crate) fn put(&self, account_id: &str, record: CollectionRecord, meta: Option<seal::Meta>) {
        if let Some(meta) = meta {
            self.opened
                .lock()
                .expect("opened")
                .entry(account_id.to_owned())
                .or_default()
                .insert(record.id.clone(), (record.sealed_meta.clone(), Some(meta)));
        }
        self.store.update(account_id, |list| {
            match list.collections.iter_mut().find(|c| c.id == record.id) {
                Some(slot) => *slot = record,
                None => list.collections.push(record),
            }
        });
    }

    pub(crate) fn drop_record(&self, account_id: &str, id: &str) {
        self.store
            .update(account_id, |list| list.collections.retain(|c| c.id != id));
        if let Some(names) = self.opened.lock().expect("opened").get_mut(account_id) {
            names.remove(id);
        }
    }

    pub(crate) fn snapshot(&self, account_id: &str) -> Option<CollectionList> {
        self.store.data(account_id)
    }

    pub(crate) fn restore_snapshot(&self, account_id: &str, list: CollectionList) {
        self.store.update(account_id, |current| *current = list);
    }

    pub fn favorites(&self, account_id: &str) -> Option<Vec<tree::CollectionEntry>> {
        let folders = self.entries(account_id, CollectionKind::Folder)?;
        let labels = self.entries(account_id, CollectionKind::Label)?;
        Some(
            folders
                .into_iter()
                .chain(labels)
                .filter(|e| e.node.favorite && !e.node.sealed)
                .collect(),
        )
    }

    pub fn names_pending(&self, account_id: &str) -> bool {
        let opened = self.opened.lock().expect("opened");
        let names = opened.get(account_id);
        self.live(account_id).into_iter().any(|c| {
            names
                .and_then(|n| n.get(&c.id))
                .is_none_or(|(sealed, _)| *sealed != c.sealed_meta)
        })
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

pub(crate) fn node_from(c: CollectionRecord, meta: Option<&seal::Meta>) -> tree::CollectionNode {
    tree::CollectionNode {
        sealed: meta.is_none(),
        name: meta.map(|m| m.name.clone()).unwrap_or_default(),
        color: meta.and_then(|m| m.color.clone()),
        favorite: meta.is_some_and(|m| m.favorite),
        id: c.id,
        kind: c.kind,
        parent_id: c.parent_id,
        position: c.position,
    }
}

pub fn subtree_ids(nodes: &[CollectionRecord], id: &str) -> Vec<String> {
    tree::subtree_ids(
        nodes
            .iter()
            .map(|c| (c.id.as_str(), c.parent_id.as_deref())),
        id,
    )
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .collections()
        .store
        .load(account_id, || collections::list(core.api(), account_id))
        .await;
    if matches!(loaded, Some(Loaded::Changed)) {
        let value = core.collections().get(account_id);
        if value.error().is_none()
            && let Some(list) = value.data().cloned()
        {
            let saving = core.clone();
            let id = account_id.to_owned();
            let _ = tokio::task::spawn_blocking(move || persist(&saving, &id, &list)).await;
        }
    }
    let opened = open_names(core, account_id).await;
    if opened || matches!(loaded, Some(Loaded::Changed)) {
        core.emit(CoreEvent::CollectionsChanged {
            account_id: account_id.to_owned(),
        });
    }
}

pub(crate) async fn settle(core: &Arc<Core>, account_id: &str) {
    core.emit(CoreEvent::CollectionsChanged {
        account_id: account_id.to_owned(),
    });
    let Some(list) = core.collections().snapshot(account_id) else {
        return;
    };
    let saving = core.clone();
    let id = account_id.to_owned();
    let _ = tokio::task::spawn_blocking(move || persist(&saving, &id, &list)).await;
}

fn persist(core: &Core, account_id: &str, list: &CollectionList) {
    let rows: Vec<CollectionRow> = list
        .collections
        .iter()
        .filter(|c| !c.deleted)
        .map(|c| CollectionRow {
            id: c.id.clone(),
            kind: c.kind.as_str().to_owned(),
            parent_id: c.parent_id.clone(),
            position: c.position,
            rev: c.rev,
            sealed_meta: c.sealed_meta.clone(),
        })
        .collect();
    let now = crate::mirror::now_iso();
    if let Err(err) = core.mirror().with_conn(account_id, |conn| {
        stored::replace(conn, &rows, &now).map_err(|e| e.to_string())
    }) {
        tracing::debug!("collections: snapshot not saved for {account_id}: {err}");
    }
}

pub fn restore(core: &Arc<Core>, account_id: &str) {
    let Ok(rows) = core.mirror().with_conn(account_id, |conn| {
        stored::all(conn).map_err(|e| e.to_string())
    }) else {
        return;
    };
    if rows.is_empty() {
        return;
    }
    let list = CollectionList {
        collections: rows
            .into_iter()
            .map(|r| CollectionRecord {
                id: r.id,
                kind: r.kind.into(),
                parent_id: r.parent_id,
                position: r.position,
                rev: r.rev,
                sealed_meta: r.sealed_meta,
                deleted: false,
            })
            .collect(),
    };
    if core.collections().store.seed(account_id, list) {
        core.emit(CoreEvent::CollectionsChanged {
            account_id: account_id.to_owned(),
        });
        reopen(core, account_id);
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
                let meta = seal::open_meta(worker.keystore(), &account, &sealed);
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

    const BODY: &str = r#"{"collections":[{"id":"f1","kind":"folder","parentId":null,"position":1024,"rev":3,"sealedMeta":"AAAA","deleted":false},{"id":"f2","kind":"folder","parentId":"f1","position":2048,"rev":1,"sealedMeta":"BBBB","deleted":true}]}"#;

    #[tokio::test]
    async fn a_load_saves_the_live_records_and_a_cold_start_restores_them() {
        use crate::stub::{ACCOUNT, Stub, json};
        let stub = Stub::start(|_, _| json("200 OK", BODY)).await;
        let core = Arc::new(Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth()
            .adopt(ACCOUNT, "held", std::time::Duration::from_secs(900), None);
        let conn = rusqlite::Connection::open_in_memory().expect("db");
        thelemail_store::migrations::migrate(&conn).expect("migrate");
        core.mirror()
            .adopt_connection(ACCOUNT, conn)
            .expect("adopt");

        load(&core, ACCOUNT).await;
        core.collections().forget(ACCOUNT);
        assert!(!core.collections().is_loaded(ACCOUNT));

        let mut events = core.subscribe();
        restore(&core, ACCOUNT);
        let live = core.collections().live(ACCOUNT);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, "f1");
        assert_eq!(live[0].rev, 3);
        assert_eq!(live[0].kind, CollectionKind::Folder);
        assert!(matches!(
            events.try_recv(),
            Ok(CoreEvent::CollectionsChanged { account_id }) if account_id == ACCOUNT
        ));
    }
}
