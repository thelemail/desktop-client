use std::sync::Mutex;

use serde_json::{Value, json};

use super::*;
use crate::api::{ErrorBody, ErrorCode};
use crate::directory::tests::{rig, unlock};
use crate::stub::{Seen, Stub, json as reply};

type Route = Arc<Mutex<Box<dyn Fn(&Seen, usize) -> String + Send>>>;

struct Rig {
    stub: Stub,
    core: Arc<Core>,
    account: String,
    route: Route,
}

impl Rig {
    async fn new(folders: &[(&str, Option<&str>, i64, &str)]) -> Self {
        let route: Route = Arc::new(Mutex::new(Box::new(|_, _| {
            reply("500 Internal Server Error", "{}")
        })));
        let routed = route.clone();
        let (stub, core, account) =
            rig(move |seen, hits| (routed.lock().unwrap())(seen, hits)).await;
        unlock(&core, &account);
        let list = json!({
            "collections": folders
                .iter()
                .map(|(id, parent, position, name)| record(&core, &account, id, *parent, *position, name, 1))
                .collect::<Vec<_>>()
        })
        .to_string();
        let rig = Self {
            stub,
            core,
            account,
            route,
        };
        rig.answer(move |seen, _| {
            if seen.method == "GET" {
                reply("200 OK", &list)
            } else {
                reply("500 Internal Server Error", "{}")
            }
        });
        super::super::load(&rig.core, &rig.account).await;
        rig
    }

    fn answer(&self, f: impl Fn(&Seen, usize) -> String + Send + 'static) {
        *self.route.lock().unwrap() = Box::new(f);
    }

    fn sent(&self) -> Vec<Seen> {
        self.stub
            .seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.method != "GET")
            .cloned()
            .collect()
    }

    fn node(&self, id: &str) -> CollectionNode {
        node(&self.core, &self.account, id).expect("node")
    }

    fn sealer(&self) -> impl Fn(Meta) -> std::future::Ready<Result<SealedMeta, SealError>> + '_ {
        |meta| std::future::ready(seal::seal_with(self.core.keystore(), &self.account, &meta))
    }
}

fn record(
    core: &Core,
    account: &str,
    id: &str,
    parent: Option<&str>,
    position: i64,
    name: &str,
    rev: i64,
) -> Value {
    let sealed = seal::seal_with(
        core.keystore(),
        account,
        &Meta {
            name: name.to_owned(),
            color: None,
            favorite: false,
        },
    )
    .unwrap();
    json!({"id": id, "kind": "folder", "parentId": parent, "position": position, "rev": rev,
           "sealedMeta": sealed.sealed_meta, "deleted": false})
}

fn conflict_with(message: &str) -> ApiError {
    ApiError::Conflict(Some(ErrorBody {
        code: ErrorCode::from("conflict".to_owned()),
        message: message.to_owned(),
        request_id: None,
        retry_after_seconds: None,
    }))
}

const TREE: &[(&str, Option<&str>, i64, &str)] = &[
    ("a", None, 1024, "Alpha"),
    ("b", None, 2048, "Beta"),
    ("c", None, 3072, "Gamma"),
    ("a1", Some("a"), 1024, "One"),
    ("a2", Some("a"), 2048, "Two"),
];

#[tokio::test]
async fn a_reorder_ranks_the_siblings_and_keeps_the_server_revs() {
    let rig = Rig::new(TREE).await;
    rig.answer(|seen, _| {
        if seen.method == "PUT" {
            reply(
                "200 OK",
                r#"{"collections":[{"id":"c","kind":"folder","position":1024,"rev":2},{"id":"a","kind":"folder","position":2048,"rev":2},{"id":"b","kind":"folder","position":3072,"rev":2}]}"#,
            )
        } else {
            reply("500 Internal Server Error", "{}")
        }
    });
    let ids = ["c", "a", "b"].map(str::to_owned);
    reorder(&rig.core, &rig.account, CollectionKind::Folder, None, &ids)
        .await
        .unwrap();
    let sent = rig.sent();
    assert_eq!(sent[0].path, "/v1/mail/collections/order");
    assert_eq!(
        serde_json::from_str::<Value>(&sent[0].body).unwrap(),
        json!({"kind": "folder", "parentId": null, "items": [
            {"id": "c", "baseRev": 1}, {"id": "a", "baseRev": 1}, {"id": "b", "baseRev": 1}]})
    );
    assert_eq!(rig.node("c").position, 1024.0);
    assert_eq!(
        rig.core
            .collections()
            .record(&rig.account, "a")
            .unwrap()
            .rev,
        2
    );
    assert_eq!(rig.node("a").name, "Alpha");
}

#[tokio::test]
async fn a_failed_reorder_puts_the_old_order_back() {
    let rig = Rig::new(TREE).await;
    let ids = ["c", "a", "b"].map(str::to_owned);
    let err = reorder(&rig.core, &rig.account, CollectionKind::Folder, None, &ids)
        .await
        .unwrap_err();
    assert!(matches!(err, CollectionError::Api(ApiError::Server { .. })));
    assert_eq!(rig.node("a").position, 1024.0);
    assert_eq!(rig.node("c").position, 3072.0);
}

#[tokio::test]
async fn a_move_between_siblings_lands_in_the_gap_with_one_patch() {
    let rig = Rig::new(TREE).await;
    rig.answer(|seen, _| {
        if seen.method == "PATCH" {
            reply(
                "200 OK",
                r#"{"id":"c","kind":"folder","parentId":"a","position":1536,"rev":2}"#,
            )
        } else {
            reply("500 Internal Server Error", "{}")
        }
    });
    move_to(&rig.core, &rig.account, "c", Some("a".into()), Some(1))
        .await
        .unwrap();
    let sent = rig.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].path, "/v1/mail/collections/c");
    assert_eq!(
        serde_json::from_str::<Value>(&sent[0].body).unwrap(),
        json!({"parent": {"id": "a"}, "position": 1536.0, "baseRev": 1})
    );
    let moved = rig.node("c");
    assert_eq!(moved.parent_id.as_deref(), Some("a"));
    assert_eq!(moved.name, "Gamma");
}

#[tokio::test]
async fn a_move_to_the_top_level_appends_last() {
    let rig = Rig::new(TREE).await;
    rig.answer(|seen, _| {
        if seen.method == "PATCH" {
            reply(
                "200 OK",
                r#"{"id":"a1","kind":"folder","parentId":null,"position":4096,"rev":2}"#,
            )
        } else {
            reply("500 Internal Server Error", "{}")
        }
    });
    move_to(&rig.core, &rig.account, "a1", None, None)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&rig.sent()[0].body).unwrap(),
        json!({"parent": {"id": null}, "position": 4096.0, "baseRev": 1})
    );
}

#[tokio::test]
async fn a_failed_move_puts_the_item_back() {
    let rig = Rig::new(TREE).await;
    let err = move_to(&rig.core, &rig.account, "c", Some("a".into()), None)
        .await
        .unwrap_err();
    assert!(matches!(err, CollectionError::Api(_)));
    let back = rig.node("c");
    assert_eq!(back.parent_id, None);
    assert_eq!(back.position, 3072.0);
}

#[tokio::test]
async fn a_move_into_its_own_subtree_is_refused_before_the_server() {
    let rig = Rig::new(TREE).await;
    let err = move_to(&rig.core, &rig.account, "a", Some("a1".into()), None)
        .await
        .unwrap_err();
    assert_eq!(err, CollectionError::Move(MoveProblem::Inside));
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn a_stale_move_reloads_and_retries_once() {
    let rig = Rig::new(TREE).await;
    rig.answer(|seen, hits| match seen.method.as_str() {
        "PATCH" if hits == 1 => reply(
            "409 Conflict",
            r#"{"error":{"code":"conflict","message":"stale"}}"#,
        ),
        "PATCH" => reply(
            "200 OK",
            r#"{"id":"c","kind":"folder","parentId":"a","position":3072,"rev":3}"#,
        ),
        _ => reply("500 Internal Server Error", "{}"),
    });
    move_to(&rig.core, &rig.account, "c", Some("a".into()), None)
        .await
        .unwrap();
    assert_eq!(rig.sent().len(), 2);
    assert_eq!(rig.node("c").parent_id.as_deref(), Some("a"));
}

#[tokio::test]
async fn a_rename_reseals_and_a_failure_restores_the_name() {
    let rig = Rig::new(TREE).await;
    let change = Edit {
        name: Some("  Delta ".into()),
        ..Edit::default()
    };
    let err = edit_with(&rig.core, &rig.account, "b", change.clone(), rig.sealer())
        .await
        .unwrap_err();
    assert!(matches!(err, CollectionError::Api(_)));
    assert_eq!(rig.node("b").name, "Beta");

    let core = rig.core.clone();
    let account = rig.account.clone();
    let sealed = record(&core, &account, "b", None, 2048, "Delta", 2);
    let body = json!({"id": "b", "kind": "folder", "parentId": null, "position": 2048, "rev": 2,
                      "sealedMeta": sealed["sealedMeta"]})
    .to_string();
    rig.answer(move |seen, _| {
        if seen.method == "PATCH" {
            reply("200 OK", &body)
        } else {
            reply("500 Internal Server Error", "{}")
        }
    });
    edit_with(&rig.core, &rig.account, "b", change, rig.sealer())
        .await
        .unwrap();
    let sent = rig.sent();
    let patch: Value = serde_json::from_str(&sent.last().unwrap().body).unwrap();
    assert_eq!(patch["baseRev"], 1);
    assert_eq!(patch["meta"]["metaSchemaVersion"], 2);
    assert!(patch.get("parent").is_none());
    let renamed = rig.node("b");
    assert_eq!(renamed.name, "Delta");
    assert!(!renamed.sealed);
}

#[tokio::test]
async fn a_duplicate_name_is_refused_before_sealing() {
    let rig = Rig::new(TREE).await;
    let change = Edit {
        name: Some("alpha".into()),
        ..Edit::default()
    };
    let err = edit_with(&rig.core, &rig.account, "b", change, rig.sealer())
        .await
        .unwrap_err();
    assert_eq!(err, CollectionError::Name(NameProblem::Duplicate));
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn an_unchanged_edit_sends_nothing() {
    let rig = Rig::new(TREE).await;
    let change = Edit {
        name: Some("Beta".into()),
        favorite: Some(false),
        ..Edit::default()
    };
    edit_with(&rig.core, &rig.account, "b", change, rig.sealer())
        .await
        .unwrap();
    assert!(rig.sent().is_empty());
}

#[tokio::test]
async fn a_folder_delete_needs_a_destination_and_no_children() {
    let rig = Rig::new(TREE).await;
    assert_eq!(
        remove(&rig.core, &rig.account, "a", Some(Destination::Inbox)).await,
        Err(CollectionError::HasChildren)
    );
    assert_eq!(
        remove(&rig.core, &rig.account, "b", None).await,
        Err(CollectionError::Unavailable)
    );
    assert_eq!(
        remove(
            &rig.core,
            &rig.account,
            "b",
            Some(Destination::Folder("b".into()))
        )
        .await,
        Err(CollectionError::Move(MoveProblem::Missing))
    );
    assert!(rig.sent().is_empty());

    rig.answer(|seen, _| {
        if seen.method == "DELETE" {
            reply(
                "200 OK",
                r#"{"id":"b","kind":"folder","position":2048,"rev":2,"deleted":true}"#,
            )
        } else {
            reply("500 Internal Server Error", "{}")
        }
    });
    remove(
        &rig.core,
        &rig.account,
        "b",
        Some(Destination::Folder("c".into())),
    )
    .await
    .unwrap();
    assert_eq!(
        rig.sent().last().unwrap().path,
        "/v1/mail/collections/b?baseRev=1&destination=folder&destinationFolderId=c"
    );
    assert!(node(&rig.core, &rig.account, "b").is_none());
}

#[test]
fn server_conflicts_map_to_the_web_reasons() {
    assert_eq!(
        CollectionError::from(conflict_with("A folder can't go inside itself")),
        CollectionError::Move(MoveProblem::Inside)
    );
    assert_eq!(
        CollectionError::from(conflict_with("Folders can be at most 16 levels deep")),
        CollectionError::Move(MoveProblem::TooDeep)
    );
    assert_eq!(
        CollectionError::from(conflict_with("Move or delete what's inside first")),
        CollectionError::HasChildren
    );
    assert_eq!(
        CollectionError::from(conflict_with("Folder limit reached")),
        CollectionError::Limit
    );
    assert_eq!(
        CollectionError::from(conflict_with("Changed on another device")),
        CollectionError::ChangedElsewhere
    );
    assert_eq!(
        CollectionError::from(ApiError::NotFound(None)),
        CollectionError::Move(MoveProblem::Missing)
    );
    assert!(matches!(
        CollectionError::from(ApiError::Network),
        CollectionError::Api(ApiError::Network)
    ));
}
