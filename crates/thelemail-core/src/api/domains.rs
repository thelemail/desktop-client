use serde::{Deserialize, Serialize};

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

wire_enum!(CheckResult {
    OwnershipMissing => "ownership_missing",
    OwnershipMismatch => "ownership_mismatch",
    OwnershipWildcard => "ownership_wildcard",
    ClaimedElsewhere => "claimed_elsewhere",
    DkimMissing => "dkim_missing",
    DkimMismatch => "dkim_mismatch",
    SpfMissing => "spf_missing",
    SpfMismatch => "spf_mismatch",
    DmarcMissing => "dmarc_missing",
    MxMissing => "mx_missing",
    MxMismatch => "mx_mismatch",
    DnsUnavailable => "dns_unavailable",
});

wire_enum!(RecordKind {
    Ownership => "ownership",
    Mx => "mx",
    Dkim => "dkim",
    Spf => "spf",
    Dmarc => "dmarc",
    Wkd => "wkd",
});

wire_enum!(RecordType {
    Txt => "TXT",
    Mx => "MX",
    Cname => "CNAME",
});

wire_enum!(RecordStatus {
    Ok => "ok",
    Missing => "missing",
    Mismatch => "mismatch",
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCheck {
    pub stage: CheckStage,
    pub state: CheckState,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub deadline_at: Option<String>,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub next_check_at: Option<String>,
    #[serde(default)]
    pub result: Option<CheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomDomain {
    pub id: String,
    #[serde(default)]
    pub workspace_id: String,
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
    pub wkd_verified_at: Option<String>,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<CheckResult>,
    #[serde(default)]
    pub check: Option<DomainCheck>,
    #[serde(default)]
    pub ownership_missing_since: Option<String>,
    #[serde(default)]
    pub release_at: Option<String>,
    #[serde(default)]
    pub actionable_stage: Option<CheckStage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DnsRecord {
    pub kind: RecordKind,
    pub phase: CheckStage,
    #[serde(rename = "type")]
    pub record_type: RecordType,
    pub host: String,
    pub value: String,
    #[serde(default)]
    pub required: bool,
    pub status: RecordStatus,
    #[serde(default)]
    pub verified_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DomainWithRecords {
    pub domain: CustomDomain,
    #[serde(default)]
    pub records: Vec<DnsRecord>,
}

#[derive(Deserialize)]
struct List {
    #[serde(default)]
    domains: Vec<CustomDomain>,
}

#[derive(Serialize)]
struct NewDomain<'a> {
    domain: &'a str,
}

#[derive(Serialize)]
struct StartCheck<'a> {
    stage: &'a CheckStage,
}

fn domains_path(workspace_id: &str) -> String {
    format!("/v1/workspaces/{}/domains", segment(workspace_id))
}

fn domain_path(workspace_id: &str, domain_id: &str) -> String {
    format!("{}/{}", domains_path(workspace_id), segment(domain_id))
}

pub async fn list(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
) -> Result<Vec<CustomDomain>, ApiError> {
    let list: List = api
        .json(account_id, Call::get(domains_path(workspace_id)))
        .await?;
    Ok(list.domains)
}

pub async fn create(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    domain: &str,
) -> Result<DomainWithRecords, ApiError> {
    api.json(
        account_id,
        Call::post(domains_path(workspace_id)).json(&NewDomain { domain }),
    )
    .await
}

pub async fn get(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    domain_id: &str,
) -> Result<DomainWithRecords, ApiError> {
    api.json(account_id, Call::get(domain_path(workspace_id, domain_id)))
        .await
}

pub async fn start_check(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    domain_id: &str,
    stage: &CheckStage,
) -> Result<DomainWithRecords, ApiError> {
    let path = format!("{}/checks", domain_path(workspace_id, domain_id));
    api.json(account_id, Call::post(path).json(&StartCheck { stage }))
        .await
}

pub async fn delete(
    api: Api<'_>,
    account_id: &str,
    workspace_id: &str,
    domain_id: &str,
) -> Result<(), ApiError> {
    api.empty(
        account_id,
        Call::delete(domain_path(workspace_id, domain_id)),
    )
    .await
}
