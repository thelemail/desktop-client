use serde::{Deserialize, Serialize};

use super::{Api, ApiError, Call};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureRecord {
    pub id: String,
    pub account_id: String,
    pub address_id: String,
    #[serde(default)]
    pub sealed_body: Option<String>,
    #[serde(default)]
    pub body_key_fingerprint: Option<String>,
    #[serde(default)]
    pub body_html: Option<String>,
    pub enabled: bool,
    pub append_on_reply: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSignatureInput {
    pub sealed_body: String,
    pub body_key_fingerprint: String,
    pub enabled: bool,
    pub append_on_reply: bool,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    signatures: Vec<SignatureRecord>,
}

pub async fn list(api: Api<'_>, account_id: &str) -> Result<Vec<SignatureRecord>, ApiError> {
    let list: List = api.json(account_id, Call::get("/v1/me/signatures")).await?;
    Ok(list.signatures)
}

fn address_path(address_id: &str) -> String {
    format!(
        "/v1/me/addresses/{}/signature",
        url::form_urlencoded::byte_serialize(address_id.as_bytes()).collect::<String>()
    )
}

pub async fn upsert(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    input: &UpsertSignatureInput,
) -> Result<SignatureRecord, ApiError> {
    api.json(account_id, Call::put(address_path(address_id)).json(input))
        .await
}

pub async fn delete(api: Api<'_>, account_id: &str, address_id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete(address_path(address_id)))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageUploadRequest {
    pub address_id: String,
    pub ciphertext_size_bytes: u64,
    pub ciphertext_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageUploadGrant {
    pub upload_path: String,
    pub object_key: String,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitImage {
    pub address_id: String,
    pub object_key: String,
    pub ciphertext_size_bytes: u64,
    pub ciphertext_sha256: String,
    pub key_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureImage {
    pub id: String,
    pub object_key: String,
    #[serde(default)]
    pub size_bytes: u64,
}

pub async fn image_upload_url(
    api: Api<'_>,
    account_id: &str,
    input: &ImageUploadRequest,
) -> Result<ImageUploadGrant, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/me/signature-images/upload-url").json(input),
    )
    .await
}

pub async fn commit_image(
    api: Api<'_>,
    account_id: &str,
    input: &CommitImage,
) -> Result<SignatureImage, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/me/signature-images").json(input),
    )
    .await
}

pub fn image_content_path(address_id: &str, object_key: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("addressId", address_id)
        .append_pair("objectKey", object_key)
        .finish();
    format!("/v1/me/signature-images/content?{query}")
}

pub async fn image_content(
    api: Api<'_>,
    account_id: &str,
    address_id: &str,
    object_key: &str,
) -> Result<Vec<u8>, ApiError> {
    let resp = api
        .send(
            account_id,
            Call::get(image_content_path(address_id, object_key)),
        )
        .await?;
    Ok(resp.body)
}
