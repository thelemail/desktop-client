use serde::Deserialize;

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
