use std::sync::Arc;

use thelemail_state::Resource;

use crate::account::Store;
use crate::account::store::Loaded;
use crate::addresses::manage;
use crate::api::domains::{self, CheckStage, CustomDomain, DomainWithRecords};
use crate::api::{ApiError, workspaces};
use crate::{Core, CoreEvent};

const SEP: char = '\u{1f}';

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DomainList {
    pub workspace_id: String,
    pub domains: Vec<CustomDomain>,
}

#[derive(Default)]
pub struct Domains {
    list: Store<DomainList>,
    details: Store<DomainWithRecords>,
}

fn detail_key(account_id: &str, domain_id: &str) -> String {
    format!("{account_id}{SEP}{domain_id}")
}

impl Domains {
    pub fn list(&self, account_id: &str) -> Resource<DomainList, ApiError> {
        self.list.get(account_id)
    }

    pub fn detail(
        &self,
        account_id: &str,
        domain_id: &str,
    ) -> Resource<DomainWithRecords, ApiError> {
        self.details.get(&detail_key(account_id, domain_id))
    }

    pub fn domain(&self, account_id: &str, domain_id: &str) -> Option<CustomDomain> {
        self.detail(account_id, domain_id)
            .data()
            .map(|d| d.domain.clone())
            .or_else(|| {
                self.list
                    .data(account_id)?
                    .domains
                    .into_iter()
                    .find(|d| d.id == domain_id)
            })
    }

    fn upsert(&self, account_id: &str, domain: &CustomDomain) {
        self.list.update(account_id, |list| {
            match list.domains.iter_mut().find(|d| d.id == domain.id) {
                Some(slot) => *slot = domain.clone(),
                None => list.domains.push(domain.clone()),
            }
        });
    }

    fn drop_domain(&self, account_id: &str, domain_id: &str) {
        self.list.update(account_id, |list| {
            list.domains.retain(|d| d.id != domain_id);
        });
    }

    fn keep(&self, account_id: &str, detail: DomainWithRecords) {
        self.upsert(account_id, &detail.domain);
        let key = detail_key(account_id, &detail.domain.id);
        self.details.put(&key, detail);
    }

    pub fn forget(&self, account_id: &str) {
        self.list.forget(account_id);
        let prefix = format!("{account_id}{SEP}");
        self.details.forget_where(|k| k.starts_with(&prefix));
    }

    pub fn forget_all(&self) {
        self.list.forget_all();
        self.details.forget_all();
    }
}

fn changed(core: &Core, account_id: &str) {
    core.emit(CoreEvent::DomainsChanged {
        account_id: account_id.to_owned(),
    });
}

fn mirror(core: &Core, account_id: &str, domain: &CustomDomain) {
    if core.addresses().keep_domain(account_id, domain) {
        core.emit(CoreEvent::AddressesChanged {
            account_id: account_id.to_owned(),
        });
    }
}

async fn workspace_id(core: &Core, account_id: &str) -> Result<String, ApiError> {
    if let Some(list) = core.domains().list.data(account_id) {
        return Ok(list.workspace_id);
    }
    if let Some(ws) = core
        .addresses()
        .settings(account_id)
        .data()
        .and_then(|s| s.workspace.as_ref().map(|w| w.id.clone()))
    {
        return Ok(ws);
    }
    Ok(workspaces::mine(core.api(), account_id).await?.id)
}

pub async fn load(core: &Arc<Core>, account_id: &str) {
    let loaded = core
        .domains()
        .list
        .load(account_id, || async {
            let workspace_id = workspace_id(core, account_id).await?;
            let domains = domains::list(core.api(), account_id, &workspace_id).await?;
            Ok(DomainList {
                workspace_id,
                domains,
            })
        })
        .await;
    if !matches!(loaded, Some(Loaded::Changed)) {
        return;
    }
    if let Some(list) = core.domains().list.data(account_id) {
        let mut mirrored = false;
        for domain in &list.domains {
            mirrored |= core.addresses().keep_domain(account_id, domain);
        }
        if mirrored {
            core.emit(CoreEvent::AddressesChanged {
                account_id: account_id.to_owned(),
            });
        }
    }
    changed(core, account_id);
}

pub async fn load_detail(core: &Arc<Core>, account_id: &str, domain_id: &str) {
    let key = detail_key(account_id, domain_id);
    let loaded = core
        .domains()
        .details
        .load(&key, || async {
            let workspace_id = workspace_id(core, account_id).await?;
            domains::get(core.api(), account_id, &workspace_id, domain_id).await
        })
        .await;
    if !matches!(loaded, Some(Loaded::Changed)) {
        return;
    }
    match core.domains().details.get(&key) {
        Resource::Failed {
            error: ApiError::NotFound(_),
            ..
        } => {
            core.domains().drop_domain(account_id, domain_id);
            core.addresses().drop_domain(account_id, domain_id);
        }
        resource => {
            if let Some(detail) = resource.data() {
                core.domains().upsert(account_id, &detail.domain);
                mirror(core, account_id, &detail.domain);
            }
        }
    }
    changed(core, account_id);
}

async fn refresh_addresses(core: &Arc<Core>, account_id: &str) {
    manage::refresh(core, account_id).await;
}

pub async fn create(
    core: &Arc<Core>,
    account_id: &str,
    name: &str,
) -> Result<DomainWithRecords, ApiError> {
    let workspace_id = workspace_id(core, account_id).await?;
    let made = domains::create(core.api(), account_id, &workspace_id, name).await?;
    core.domains().keep(account_id, made.clone());
    changed(core, account_id);
    refresh_addresses(core, account_id).await;
    Ok(made)
}

pub async fn start_check(
    core: &Arc<Core>,
    account_id: &str,
    domain_id: &str,
    stage: &CheckStage,
) -> Result<(), ApiError> {
    let workspace_id = workspace_id(core, account_id).await?;
    match domains::start_check(core.api(), account_id, &workspace_id, domain_id, stage).await {
        Ok(detail) => {
            mirror(core, account_id, &detail.domain);
            core.domains().keep(account_id, detail);
            changed(core, account_id);
            Ok(())
        }
        Err(err) => {
            if matches!(err.status(), Some(409 | 429)) {
                load_detail(core, account_id, domain_id).await;
            }
            Err(err)
        }
    }
}

pub async fn remove(core: &Arc<Core>, account_id: &str, domain_id: &str) -> Result<(), ApiError> {
    let workspace_id = workspace_id(core, account_id).await?;
    domains::delete(core.api(), account_id, &workspace_id, domain_id).await?;
    core.domains().drop_domain(account_id, domain_id);
    core.domains()
        .details
        .forget(&detail_key(account_id, domain_id));
    changed(core, account_id);
    refresh_addresses(core, account_id).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::stub::{ACCOUNT, Stub, error, json, no_content};

    const WORKSPACE: &str = r#"{"id":"w1","ownerAccountId":"x","type":"team"}"#;
    const LIST: &str = r#"{"domains":[{"id":"d1","workspaceId":"w1","domain":"calloway.test","status":"pending","addressCount":0,"createdAt":"x","updatedAt":"x"}]}"#;
    const RUNNING: &str = r#"{"domain":{"id":"d1","workspaceId":"w1","domain":"calloway.test","status":"pending","addressCount":0,"createdAt":"x","updatedAt":"x","actionableStage":"ownership","check":{"stage":"ownership","state":"running","startedAt":"x","deadlineAt":"x","attempts":1}},"records":[{"kind":"ownership","phase":"ownership","type":"TXT","host":"_thelemail.calloway.test","value":"thelemail-verify=abc","required":true,"status":"missing"}]}"#;

    async fn core_with(stub: &Stub) -> Arc<Core> {
        let core = Arc::new(Core::with_net(
            thelemail_api::Net::new(stub.config()).expect("net"),
        ));
        core.auth()
            .adopt(ACCOUNT, "held", Duration::from_secs(900), None);
        core
    }

    fn route(path: &str, method: &str) -> Option<String> {
        match (method, path) {
            ("GET", "/v1/me/workspace") => Some(json("200 OK", WORKSPACE)),
            ("GET", "/v1/workspaces/w1/domains") => Some(json("200 OK", LIST)),
            _ => None,
        }
    }

    #[tokio::test]
    async fn the_list_loads_through_the_workspace() {
        let stub = Stub::start(|req, _| {
            route(&req.path, &req.method).unwrap_or_else(|| error("404 Not Found", "nope"))
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        let list = core.domains().list(ACCOUNT).data().cloned().expect("list");
        assert_eq!(list.workspace_id, "w1");
        assert_eq!(list.domains[0].domain, "calloway.test");
    }

    #[tokio::test]
    async fn a_failed_list_is_a_failure_not_an_empty_list() {
        let stub = Stub::start(|req, _| {
            if req.path == "/v1/me/workspace" {
                json("200 OK", WORKSPACE)
            } else {
                error("500 Internal Server Error", "internal")
            }
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        let list = core.domains().list(ACCOUNT);
        assert!(list.data().is_none());
        assert!(list.error().is_some());
    }

    #[tokio::test]
    async fn a_started_check_replaces_the_domain_in_the_list() {
        let stub = Stub::start(|req, _| {
            route(&req.path, &req.method).unwrap_or_else(|| json("200 OK", RUNNING))
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        start_check(&core, ACCOUNT, "d1", &CheckStage::Ownership)
            .await
            .expect("check");
        let listed = core.domains().list(ACCOUNT).data().cloned().expect("list");
        assert!(crate::domains::check_running(&listed.domains[0]));
        let detail = core.domains().detail(ACCOUNT, "d1");
        assert_eq!(detail.data().map(|d| d.records.len()), Some(1));
        let seen = stub.requests();
        let check = seen.iter().find(|s| s.method == "POST").expect("post");
        assert_eq!(check.path, "/v1/workspaces/w1/domains/d1/checks");
    }

    #[tokio::test]
    async fn a_refused_check_refetches_the_domain_and_still_fails() {
        let stub = Stub::start(|req, _| {
            if let Some(reply) = route(&req.path, &req.method) {
                return reply;
            }
            if req.method == "POST" {
                error("409 Conflict", "check_running")
            } else {
                json("200 OK", RUNNING)
            }
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        let err = start_check(&core, ACCOUNT, "d1", &CheckStage::Ownership)
            .await
            .expect_err("refused");
        assert_eq!(err.status(), Some(409));
        let listed = core.domains().list(ACCOUNT).data().cloned().expect("list");
        assert!(crate::domains::check_running(&listed.domains[0]));
    }

    #[tokio::test]
    async fn a_domain_gone_from_the_server_leaves_the_list() {
        let stub = Stub::start(|req, _| {
            route(&req.path, &req.method).unwrap_or_else(|| error("404 Not Found", "not_found"))
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        load_detail(&core, ACCOUNT, "d1").await;
        let listed = core.domains().list(ACCOUNT).data().cloned().expect("list");
        assert!(listed.domains.is_empty());
        assert!(matches!(
            core.domains().detail(ACCOUNT, "d1").error(),
            Some(ApiError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn a_removed_domain_leaves_the_list_and_its_records() {
        let stub = Stub::start(|req, _| {
            if let Some(reply) = route(&req.path, &req.method) {
                return reply;
            }
            match req.method.as_str() {
                "DELETE" => no_content(),
                "GET" if req.path == "/v1/workspaces/w1/domains/d1" => json("200 OK", RUNNING),
                _ => error("500 Internal Server Error", "internal"),
            }
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        load_detail(&core, ACCOUNT, "d1").await;
        remove(&core, ACCOUNT, "d1").await.expect("removed");
        let listed = core.domains().list(ACCOUNT).data().cloned().expect("list");
        assert!(listed.domains.is_empty());
        assert_eq!(core.domains().detail(ACCOUNT, "d1"), Resource::NotLoaded);
    }

    #[tokio::test]
    async fn forgetting_an_account_drops_its_domains() {
        let stub = Stub::start(|req, _| {
            route(&req.path, &req.method).unwrap_or_else(|| json("200 OK", RUNNING))
        })
        .await;
        let core = core_with(&stub).await;
        load(&core, ACCOUNT).await;
        load_detail(&core, ACCOUNT, "d1").await;
        core.domains().forget(ACCOUNT);
        assert_eq!(core.domains().list(ACCOUNT), Resource::NotLoaded);
        assert_eq!(core.domains().detail(ACCOUNT, "d1"), Resource::NotLoaded);
    }
}
