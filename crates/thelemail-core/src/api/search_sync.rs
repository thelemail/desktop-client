use serde::{Deserialize, Serialize};
use thelemail_api::UploadTarget;

use super::wire::{segment, wire_enum};
use super::{Api, ApiError, Call, ErrorCode};

const PREFIX: usize = 4;
const MAX_MANIFEST: usize = 256 << 10;

wire_enum!(ArtifactKind {
    Document => "document",
    Vectors => "vectors",
    Ocr => "ocr",
});

wire_enum!(FetchStatus {
    Ready => "ready",
    Gone => "gone",
    Deferred => "deferred",
});

wire_enum!(UploadStatus {
    Stored => "stored",
    Exists => "exists",
    Superseded => "superseded",
    Inaccessible => "inaccessible",
    StaleRevision => "stale_revision",
});

wire_enum!(Outcome {
    Released => "released",
    Failed => "failed",
    Done => "done",
});

wire_enum!(DescriptorStatus {
    Ready => "ready",
    NewerRevision => "newer_revision",
    Deleted => "deleted",
    Inaccessible => "inaccessible",
    Held => "held",
    Unavailable => "unavailable",
});

pub const MESSAGE: &str = "message";
pub const DESKTOP: &str = "desktop";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_bytes: i64,
    pub max_objects: i64,
    pub batch_items: i64,
    pub batch_bytes: i64,
    pub min_artifact_bytes: i64,
    pub max_artifact_bytes: i64,
    pub page_size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Generation {
    pub generation_id: String,
    pub product_key_epoch: i64,
    pub bundle: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncState {
    pub enabled: bool,
    #[serde(default)]
    pub policy_revision: i64,
    #[serde(default)]
    pub used_bytes: i64,
    #[serde(default)]
    pub used_objects: i64,
    #[serde(default)]
    pub generation: Option<Generation>,
    pub limits: Limits,
    #[serde(default)]
    pub default_on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewGeneration {
    pub generation_id: String,
    pub product_key_epoch: i64,
    pub bundle: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registered {
    Created(Generation),
    Exists,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactKey {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub component_epoch: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactInfo {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub component_epoch: i64,
    pub extraction_revision: i64,
    #[serde(default)]
    pub length: i64,
    #[serde(default)]
    pub sha256: String,
    pub seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactPage {
    pub items: Vec<ArtifactInfo>,
    pub through_seq: i64,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchItem {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub component_epoch: i64,
    pub status: FetchStatus,
    #[serde(default)]
    pub extraction_revision: Option<i64>,
    #[serde(default)]
    pub length: Option<i64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub item: FetchItem,
    pub bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadItem {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub component_epoch: i64,
    pub extraction_revision: i64,
    pub length: i64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadResult {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub component_epoch: i64,
    pub extraction_revision: i64,
    pub status: UploadStatus,
    #[serde(default)]
    pub seq: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadResponse {
    pub results: Vec<UploadResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRequest<'a> {
    pub generation_id: &'a str,
    pub kinds: &'a [ArtifactKind],
    pub device_class: &'a str,
    pub limit: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimItem {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimBatch {
    pub claim_id: String,
    pub expires_at: String,
    pub items: Vec<ClaimItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Renewal {
    pub claim_id: String,
    pub expires_at: String,
    pub renewed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimReport {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    pub outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimFailure {
    pub kind: ArtifactKind,
    pub source_kind: String,
    pub source_id: String,
    pub content_revision: i64,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FailurePage {
    pub items: Vec<ClaimFailure>,
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    pub content_revision: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DescriptorResult {
    pub kind: String,
    pub source_id: String,
    pub status: DescriptorStatus,
    #[serde(default)]
    pub descriptor: Option<Descriptor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DescriptorResponse {
    pub results: Vec<DescriptorResult>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Batch<'a, T> {
    generation_id: &'a str,
    items: &'a [T],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimRef<'a> {
    generation_id: &'a str,
    claim_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Release<'a> {
    generation_id: &'a str,
    claim_id: &'a str,
    items: &'a [ClaimReport],
}

pub fn encode_frames<T: Serialize>(manifest: &T, items: &[&[u8]]) -> Result<Vec<u8>, ApiError> {
    let head = serde_json::to_vec(manifest).map_err(|_| ApiError::Request)?;
    let size = u32::try_from(head.len()).map_err(|_| ApiError::Request)?;
    let mut out =
        Vec::with_capacity(PREFIX + head.len() + items.iter().map(|i| i.len()).sum::<usize>());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&head);
    for item in items {
        out.extend_from_slice(item);
    }
    Ok(out)
}

fn frame_error(what: &str) -> ApiError {
    ApiError::Decode(format!("search frame: {what}"))
}

#[derive(Deserialize)]
struct FetchManifest {
    items: Vec<FetchItem>,
}

pub fn decode_fetch(raw: &[u8]) -> Result<Vec<Fetched>, ApiError> {
    let (prefix, rest) = raw
        .split_at_checked(PREFIX)
        .ok_or_else(|| frame_error("short frame"))?;
    let size = u32::from_be_bytes([prefix[0], prefix[1], prefix[2], prefix[3]]) as usize;
    if size > MAX_MANIFEST {
        return Err(frame_error("short manifest"));
    }
    let (head, mut rest) = rest
        .split_at_checked(size)
        .ok_or_else(|| frame_error("short manifest"))?;
    let manifest: FetchManifest =
        serde_json::from_slice(head).map_err(|_| frame_error("malformed manifest"))?;
    let mut out = Vec::with_capacity(manifest.items.len());
    for item in manifest.items {
        let bytes = if item.status == FetchStatus::Ready {
            let n = item
                .length
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| frame_error("short item"))?;
            let (bytes, tail) = rest
                .split_at_checked(n)
                .ok_or_else(|| frame_error("short item"))?;
            rest = tail;
            Some(bytes.to_vec())
        } else {
            None
        };
        out.push(Fetched { item, bytes });
    }
    if !rest.is_empty() {
        return Err(frame_error("trailing bytes"));
    }
    Ok(out)
}

pub async fn state(api: Api<'_>, account_id: &str) -> Result<SyncState, ApiError> {
    api.json(account_id, Call::get("/v1/search/sync/state"))
        .await
}

pub async fn enable(api: Api<'_>, account_id: &str) -> Result<SyncState, ApiError> {
    api.json(
        account_id,
        Call::put("/v1/search/sync/settings").json(&serde_json::json!({ "enabled": true })),
    )
    .await
}

pub async fn register(
    api: Api<'_>,
    account_id: &str,
    generation: &NewGeneration,
) -> Result<Registered, ApiError> {
    let call = Call::post("/v1/search/sync/generations")
        .header("If-None-Match", "*")
        .json(generation);
    match api.json(account_id, call).await {
        Ok(created) => Ok(Registered::Created(created)),
        Err(err) if err.code() == Some(&ErrorCode::SearchGenerationExists) => {
            Ok(Registered::Exists)
        }
        Err(err) => Err(err),
    }
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    after_seq: i64,
    limit: i64,
) -> Result<ArtifactPage, ApiError> {
    let path = format!(
        "/v1/search/artifacts?generationId={}&afterSeq={after_seq}&limit={limit}",
        segment(generation_id)
    );
    api.json(account_id, Call::get(path)).await
}

pub async fn fetch(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    keys: &[ArtifactKey],
) -> Result<Vec<Fetched>, ApiError> {
    let url = api
        .net()
        .config()
        .api_base
        .join("v1/search/artifacts/fetch")
        .map_err(|_| ApiError::Request)?;
    let call = Call::post(url.to_string()).streamed().json(&Batch {
        generation_id,
        items: keys,
    });
    let resp = api.send(account_id, call).await?;
    decode_fetch(&resp.body)
}

pub async fn upload(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    items: &[(UploadItem, Vec<u8>)],
) -> Result<UploadResponse, ApiError> {
    let listed: Vec<&UploadItem> = items.iter().map(|(i, _)| i).collect();
    let manifest = Batch {
        generation_id,
        items: &listed,
    };
    let bytes: Vec<&[u8]> = items.iter().map(|(_, b)| b.as_slice()).collect();
    let body = encode_frames(&manifest, &bytes)?;
    let resp = api
        .upload(
            account_id,
            UploadTarget::Api,
            "/v1/search/artifacts",
            "application/octet-stream",
            &body,
        )
        .await?;
    serde_json::from_slice(&resp.body).map_err(|e| ApiError::Decode(e.to_string()))
}

pub async fn claim(
    api: Api<'_>,
    account_id: &str,
    request: &ClaimRequest<'_>,
) -> Result<ClaimBatch, ApiError> {
    api.json(account_id, Call::post("/v1/search/claims").json(request))
        .await
}

pub async fn renew(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    claim_id: &str,
) -> Result<Renewal, ApiError> {
    api.json(
        account_id,
        Call::post("/v1/search/claims/renew").json(&ClaimRef {
            generation_id,
            claim_id,
        }),
    )
    .await
}

pub async fn release(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    claim_id: &str,
    items: &[ClaimReport],
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::post("/v1/search/claims/release").json(&Release {
            generation_id,
            claim_id,
            items,
        }),
    )
    .await
}

pub async fn failed(
    api: Api<'_>,
    account_id: &str,
    generation_id: &str,
    after: Option<&str>,
) -> Result<FailurePage, ApiError> {
    let mut path = format!(
        "/v1/search/claims/failed?generationId={}",
        segment(generation_id)
    );
    if let Some(after) = after {
        path.push_str(&format!("&after={}", segment(after)));
    }
    api.json(account_id, Call::get(path)).await
}

pub async fn descriptors(
    api: Api<'_>,
    account_id: &str,
    source_ids: &[String],
) -> Result<DescriptorResponse, ApiError> {
    let items: Vec<_> = source_ids
        .iter()
        .map(|id| serde_json::json!({ "kind": MESSAGE, "sourceId": id }))
        .collect();
    api.json(
        account_id,
        Call::post("/v1/search/sources/descriptors").json(&serde_json::json!({ "items": items })),
    )
    .await
}
