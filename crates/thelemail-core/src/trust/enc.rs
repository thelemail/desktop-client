use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::future::{BoxFuture, FutureExt, Shared, join_all};
use serde::{Deserialize, Serialize};
use thelemail_i18n::m;
use tokio::sync::watch;

use crate::Core;
use crate::api::ApiError;
use crate::api::{directory, external_keys};
use crate::recipient::{canonical, is_platform_address};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncStatus {
    Checking,
    Internal,
    Encrypted,
    Cleartext,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncTone {
    Ok,
    Pending,
    Unknown,
    Partial,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EncSummary {
    pub tone: EncTone,
    pub label: String,
    pub title: String,
}

fn summary(tone: EncTone, label: &str, title: impl Into<String>) -> EncSummary {
    EncSummary {
        tone,
        label: label.to_owned(),
        title: title.into(),
    }
}

pub fn summarize(statuses: &[Option<EncStatus>]) -> EncSummary {
    let total = statuses.len();
    if total == 0 {
        return summary(
            EncTone::Ok,
            m::send_enc_encrypted(),
            m::send_enc_title_default(),
        );
    }
    if statuses
        .iter()
        .any(|s| matches!(s, None | Some(EncStatus::Checking)))
    {
        return summary(
            EncTone::Pending,
            m::send_enc_checking(),
            m::send_enc_title_checking(),
        );
    }
    if statuses.contains(&Some(EncStatus::Failed)) {
        return summary(
            EncTone::Unknown,
            m::send_enc_unknown(),
            m::send_enc_title_unknown(),
        );
    }
    let cleartext = statuses
        .iter()
        .filter(|s| **s == Some(EncStatus::Cleartext))
        .count();
    if cleartext == 0 {
        return summary(
            EncTone::Ok,
            m::send_enc_encrypted(),
            m::send_enc_title_all(),
        );
    }
    if cleartext == total {
        return summary(
            EncTone::None,
            m::send_enc_none(),
            if total == 1 {
                m::send_enc_title_none_one()
            } else {
                m::send_enc_title_none_many()
            },
        );
    }
    summary(
        EncTone::Partial,
        m::send_enc_partial(),
        m::send_enc_title_partial(cleartext as u64, total),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Approved {
    Internal,
    Encrypted,
    Cleartext,
}

type Check = Shared<BoxFuture<'static, ()>>;

#[derive(Default)]
struct State {
    statuses: HashMap<String, EncStatus>,
    inflight: HashMap<String, (u64, Check)>,
    next: u64,
}

#[derive(Clone)]
pub struct EncStatusTracker {
    core: Arc<Core>,
    account_id: String,
    state: Arc<Mutex<State>>,
    changed: watch::Sender<u64>,
}

async fn resolve(core: &Core, account_id: &str, email: &str) -> EncStatus {
    match directory::lookup(
        core.api(),
        account_id,
        &canonical(email),
        None,
        Default::default(),
    )
    .await
    {
        Ok(_) => return EncStatus::Internal,
        Err(ApiError::NotFound(_))
            if is_platform_address(email)
                || crate::directory::has_pin(core, account_id, &canonical(email)) =>
        {
            return EncStatus::Failed;
        }
        Err(ApiError::NotFound(_)) => {}
        Err(_) => return EncStatus::Failed,
    }
    match external_keys::lookup(core.api(), account_id, email).await {
        Ok(found) if !found.armored_key.is_empty() => EncStatus::Encrypted,
        Ok(_) | Err(ApiError::NotFound(_)) => EncStatus::Cleartext,
        Err(_) => EncStatus::Failed,
    }
}

impl EncStatusTracker {
    pub fn new(core: Arc<Core>, account_id: impl Into<String>) -> Self {
        Self {
            core,
            account_id: account_id.into(),
            state: Arc::default(),
            changed: watch::Sender::new(0),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn track(&self, emails: &[String]) {
        let settle = self.settle(emails);
        tokio::spawn(settle);
    }

    pub fn settle(&self, emails: &[String]) -> impl Future<Output = ()> + Send + 'static {
        let waits: Vec<Check> = {
            let mut state = self.state.lock().expect("enc state");
            emails
                .iter()
                .filter_map(|raw| {
                    let email = raw.to_lowercase();
                    if matches!(state.statuses.get(&email), None | Some(EncStatus::Failed)) {
                        self.check(&mut state, &email);
                    }
                    state.inflight.get(&email).map(|(_, run)| run.clone())
                })
                .collect()
        };
        join_all(waits).map(|_| ())
    }

    pub fn recheck(&self, emails: &[String]) {
        let mut state = self.state.lock().expect("enc state");
        for raw in emails {
            self.check(&mut state, &raw.to_lowercase());
        }
    }

    pub fn status_for(&self, email: &str) -> EncStatus {
        self.state
            .lock()
            .expect("enc state")
            .statuses
            .get(&email.to_lowercase())
            .copied()
            .unwrap_or(EncStatus::Checking)
    }

    pub fn approvals(&self, emails: &[String]) -> HashMap<String, Approved> {
        let state = self.state.lock().expect("enc state");
        emails
            .iter()
            .filter_map(|raw| {
                let email = raw.to_lowercase();
                let approved = match state.statuses.get(&email)? {
                    EncStatus::Internal => Approved::Internal,
                    EncStatus::Encrypted => Approved::Encrypted,
                    EncStatus::Cleartext => Approved::Cleartext,
                    EncStatus::Checking | EncStatus::Failed => return None,
                };
                Some((email, approved))
            })
            .collect()
    }

    fn set(&self, state: &mut State, email: &str, status: EncStatus) {
        state.statuses.insert(email.to_owned(), status);
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn check(&self, state: &mut State, email: &str) {
        self.set(state, email, EncStatus::Checking);
        state.next += 1;
        let generation = state.next;
        let (core, account_id, shared, owner) = (
            self.core.clone(),
            self.account_id.clone(),
            self.state.clone(),
            self.clone(),
        );
        let address = email.to_owned();
        let run = async move {
            let status = resolve(&core, &account_id, &address).await;
            let mut state = shared.lock().expect("enc state");
            owner.set(&mut state, &address, status);
            if state
                .inflight
                .get(&address)
                .is_some_and(|(g, _)| *g == generation)
            {
                state.inflight.remove(&address);
            }
        }
        .boxed()
        .shared();
        state
            .inflight
            .insert(email.to_owned(), (generation, run.clone()));
        tokio::spawn(run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_or_fully_keyed_list_is_encrypted() {
        assert_eq!(summarize(&[]).tone, EncTone::Ok);
        let keyed = [Some(EncStatus::Internal), Some(EncStatus::Encrypted)];
        assert_eq!(summarize(&keyed).tone, EncTone::Ok);
    }

    #[test]
    fn pending_outranks_failure_and_failure_outranks_cleartext() {
        let pending = [Some(EncStatus::Failed), Some(EncStatus::Checking)];
        assert_eq!(summarize(&pending).tone, EncTone::Pending);
        assert_eq!(summarize(&[None]).tone, EncTone::Pending);
        let unknown = [Some(EncStatus::Cleartext), Some(EncStatus::Failed)];
        assert_eq!(summarize(&unknown).tone, EncTone::Unknown);
        let partial = [Some(EncStatus::Cleartext), Some(EncStatus::Internal)];
        assert_eq!(summarize(&partial).tone, EncTone::Partial);
        assert_eq!(summarize(&[Some(EncStatus::Cleartext)]).tone, EncTone::None);
    }
}
