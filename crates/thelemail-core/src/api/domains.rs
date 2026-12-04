use serde::Deserialize;

use super::wire::{segment, wire_enum};
use super::{Api, ApiError, Call};

wire_enum!(DomainStatus {
    Pending => "pending",
    Owned => "owned",
    Ready => "ready",
    Active => "active",
    Failed => "failed",
});

wire_enum!(CheckStage {
    Ownership => "ownership",
    Sending => "sending",
    Routing => "routing",
});

wire_enum!(CheckState {
    Running => "running",
    Expired => "expired",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCheck {
    pub stage: CheckStage,
    pub state: CheckState,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDomain {
    pub id: String,
    pub domain: String,
    pub status: DomainStatus,
    #[serde(default)]
    pub address_count: i64,
    #[serde(default)]
    pub dormant_at: Option<String>,
    #[serde(default)]
    pub ownership_verified_at: Option<String>,
    #[serde(default)]
    pub mx_verified_at: Option<String>,
    #[serde(default)]
    pub dkim_verified_at: Option<String>,
    #[serde(default)]
    pub spf_verified_at: Option<String>,
    #[serde(default)]
    pub dmarc_verified_at: Option<String>,
    #[serde(default)]
    pub ownership_missing_since: Option<String>,
    #[serde(default)]
    pub check: Option<DomainCheck>,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    domains: Vec<CustomDomain>,
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<CustomDomain>, ApiError> {
    let path = format!("/v1/workspaces/{}/domains", segment(workspace_id));
    let list: List = api.json(account_id, Call::get(path)).await?;
    Ok(list.domains)
}
