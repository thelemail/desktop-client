use serde::{Deserialize, Serialize};

use super::wire::wire_enum;
use super::{Api, ApiError, Call};

wire_enum!(CollectionKind {
    Folder => "folder",
    Label => "label",
});

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionRecord {
    pub id: String,
    pub kind: CollectionKind,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub rev: i64,
    #[serde(default)]
    pub sealed_meta: String,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct CollectionList {
    pub collections: Vec<CollectionRecord>,
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<CollectionList, ApiError> {
    api.json(account_id, Call::get("/v1/mail/collections"))
        .await
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaBody {
    pub sealed_meta: String,
    pub meta_key_fingerprint: String,
    pub meta_schema_version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateBody {
    pub kind: CollectionKind,
    pub parent_id: Option<String>,
    pub position: f64,
    #[serde(flatten)]
    pub meta: MetaBody,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParentRef {
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<MetaBody>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<ParentRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
    pub base_rev: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderItem {
    pub id: String,
    pub base_rev: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderBody {
    pub kind: CollectionKind,
    pub parent_id: Option<String>,
    pub items: Vec<OrderItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Destination {
    Inbox,
    Archive,
    Folder(String),
}

fn item_path(id: &str) -> String {
    let id: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    format!("/v1/mail/collections/{id}")
}

pub fn delete_path(id: &str, base_rev: i64, destination: Option<&Destination>) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("baseRev", &base_rev.to_string());
    match destination {
        Some(Destination::Inbox) => {
            q.append_pair("destination", "inbox");
        }
        Some(Destination::Archive) => {
            q.append_pair("destination", "archive");
        }
        Some(Destination::Folder(folder)) => {
            q.append_pair("destination", "folder");
            q.append_pair("destinationFolderId", folder);
        }
        None => {}
    }
    format!("{}?{}", item_path(id), q.finish())
}

pub async fn create(
    api: Api<'_>,
    account_id: &str,
    body: &CreateBody,
) -> Result<CollectionRecord, ApiError> {
    api.json(account_id, Call::post("/v1/mail/collections").json(body))
        .await
}

pub async fn update(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    body: &UpdateBody,
) -> Result<CollectionRecord, ApiError> {
    api.json(account_id, Call::patch(item_path(id)).json(body))
        .await
}

pub async fn reorder(
    api: Api<'_>,
    account_id: &str,
    body: &OrderBody,
) -> Result<CollectionList, ApiError> {
    api.json(
        account_id,
        Call::put("/v1/mail/collections/order").json(body),
    )
    .await
}

pub async fn delete(
    api: Api<'_>,
    account_id: &str,
    id: &str,
    base_rev: i64,
    destination: Option<&Destination>,
) -> Result<CollectionRecord, ApiError> {
    api.json(
        account_id,
        Call::delete(delete_path(id, base_rev, destination)),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_top_level_parent_is_sent_as_null() {
        let body = UpdateBody {
            parent: Some(ParentRef { id: None }),
            position: Some(2048.0),
            base_rev: 4,
            ..UpdateBody::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"parent": {"id": null}, "position": 2048.0, "baseRev": 4})
        );
    }

    #[test]
    fn a_meta_only_patch_leaves_parent_and_position_out() {
        let body = UpdateBody {
            meta: Some(MetaBody {
                sealed_meta: "S".into(),
                meta_key_fingerprint: "F".into(),
                meta_schema_version: 2,
            }),
            base_rev: 1,
            ..UpdateBody::default()
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"meta": {"sealedMeta": "S", "metaKeyFingerprint": "F", "metaSchemaVersion": 2}, "baseRev": 1})
        );
    }

    #[test]
    fn a_create_flattens_the_sealed_meta() {
        let body = CreateBody {
            kind: CollectionKind::Label,
            parent_id: None,
            position: 1024.0,
            meta: MetaBody {
                sealed_meta: "S".into(),
                meta_key_fingerprint: "F".into(),
                meta_schema_version: 2,
            },
        };
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            serde_json::json!({"kind": "label", "parentId": null, "position": 1024.0, "sealedMeta": "S", "metaKeyFingerprint": "F", "metaSchemaVersion": 2})
        );
    }

    #[test]
    fn a_delete_carries_the_destination() {
        assert_eq!(
            delete_path("a b", 3, Some(&Destination::Folder("f/1".into()))),
            "/v1/mail/collections/a+b?baseRev=3&destination=folder&destinationFolderId=f%2F1"
        );
        assert_eq!(
            delete_path("l1", 7, None),
            "/v1/mail/collections/l1?baseRev=7"
        );
        assert_eq!(
            delete_path("f1", 1, Some(&Destination::Archive)),
            "/v1/mail/collections/f1?baseRev=1&destination=archive"
        );
    }
}
