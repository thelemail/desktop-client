use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::wire::segment;
use super::{Api, ApiError, Call, ErrorCode};

const BASE: &str = "/v1/me/recovery-kits";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Package {
    pub kit_id: String,
    pub snapshot_revision: i64,
    pub sha256: String,
    #[serde(default)]
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub available: bool,
    #[serde(default)]
    pub latest: Option<Package>,
    #[serde(default)]
    pub checked: Option<Package>,
    #[serde(default)]
    pub refresh_due: bool,
    #[serde(default)]
    pub replace_due: bool,
    #[serde(default)]
    pub online: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    None,
    Phrase,
    Offline,
    Unchecked,
    Checked,
    Refresh,
    Replace,
}

impl Status {
    pub fn phase(&self, recovery_enabled: bool) -> Phase {
        let Some(latest) = &self.latest else {
            return if recovery_enabled {
                Phase::Phrase
            } else {
                Phase::None
            };
        };
        if self.replace_due {
            return Phase::Replace;
        }
        if !self.online {
            return Phase::Offline;
        }
        if self.checked.as_ref().map(|p| &p.kit_id) != Some(&latest.kit_id) {
            return Phase::Unchecked;
        }
        if latest.checked_at.is_some() && !self.refresh_due {
            Phase::Checked
        } else {
            Phase::Refresh
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reserve<'a> {
    kit_id: &'a str,
    package_sha256: &'a str,
}

#[derive(Serialize)]
struct Checked<'a> {
    sha256: &'a str,
}

fn package_path(kit_id: &str, revision: i64) -> String {
    format!("{BASE}/{}/packages/{revision}", segment(kit_id))
}

fn large(api: Api<'_>, path: &str) -> Result<Call, ApiError> {
    let url = api
        .net()
        .config()
        .api_base
        .join(path)
        .map_err(|_| ApiError::Request)?;
    Ok(Call::blob(url.to_string()))
}

pub async fn status(api: Api<'_>, account_id: &str) -> Result<Status, ApiError> {
    match api.json(account_id, Call::get(BASE)).await {
        Err(err) if err.code() == Some(&ErrorCode::AuthOriginRequired) => Ok(Status::default()),
        other => other,
    }
}

pub async fn sources(api: Api<'_>, account_id: &str) -> Result<Value, ApiError> {
    let call = large(api, &format!("{BASE}/sources"))?;
    api.json(account_id, call).await
}

pub async fn reserve(
    api: Api<'_>,
    account_id: &str,
    kit_id: &str,
    package_sha256: &str,
) -> Result<(), ApiError> {
    let call = Call::post(BASE).json(&Reserve {
        kit_id,
        package_sha256,
    });
    api.empty(account_id, call).await
}

pub async fn remove(api: Api<'_>, account_id: &str) -> Result<(), ApiError> {
    api.empty(account_id, Call::delete(BASE)).await
}

pub async fn put(
    api: Api<'_>,
    account_id: &str,
    kit_id: &str,
    revision: i64,
    bytes: &[u8],
) -> Result<Package, ApiError> {
    let response = api
        .upload(
            account_id,
            thelemail_api::UploadTarget::Api,
            &package_path(kit_id, revision),
            "application/octet-stream",
            bytes,
        )
        .await?;
    serde_json::from_slice(&response.body).map_err(|err| ApiError::Decode(err.to_string()))
}

pub async fn download(
    api: Api<'_>,
    account_id: &str,
    kit_id: &str,
    revision: i64,
) -> Result<Vec<u8>, ApiError> {
    let call = large(api, &package_path(kit_id, revision))?;
    Ok(api.send(account_id, call).await?.body)
}

pub async fn mark_checked(
    api: Api<'_>,
    account_id: &str,
    package: &Package,
) -> Result<(), ApiError> {
    let path = format!(
        "{}/checked",
        package_path(&package.kit_id, package.snapshot_revision)
    );
    let call = Call::post(path).json(&Checked {
        sha256: &package.sha256,
    });
    api.empty(account_id, call).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(kit_id: &str, revision: i64, checked: bool) -> Package {
        Package {
            kit_id: kit_id.into(),
            snapshot_revision: revision,
            sha256: "aa".into(),
            checked_at: checked.then(|| "2026-12-30T00:00:00Z".into()),
        }
    }

    fn status(latest: Option<Package>, checked: Option<Package>) -> Status {
        Status {
            available: true,
            latest,
            checked,
            refresh_due: false,
            replace_due: false,
            online: true,
        }
    }

    #[test]
    fn a_kit_counts_as_checked_only_for_its_newest_file() {
        assert_eq!(status(None, None).phase(false), Phase::None);
        let fresh = status(Some(package("a", 1, false)), None);
        assert_eq!(fresh.phase(false), Phase::Unchecked);
        let first = package("a", 1, true);
        let done = status(Some(first.clone()), Some(first.clone()));
        assert_eq!(done.phase(false), Phase::Checked);
        let newer = status(Some(package("a", 2, false)), Some(first.clone()));
        assert_eq!(newer.phase(false), Phase::Refresh);
        let replaced = status(Some(package("b", 1, false)), Some(first.clone()));
        assert_eq!(replaced.phase(false), Phase::Unchecked);
        let mut stale = done;
        stale.refresh_due = true;
        assert_eq!(stale.phase(false), Phase::Refresh);
        stale.online = false;
        assert_eq!(stale.phase(false), Phase::Offline);
        stale.replace_due = true;
        assert_eq!(stale.phase(false), Phase::Replace);
    }

    #[test]
    fn an_account_without_a_head_is_still_offered_a_kit() {
        assert_eq!(Status::default().phase(true), Phase::Phrase);
        assert_eq!(Status::default().phase(false), Phase::None);
    }
}
