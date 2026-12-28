use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use thelemail_keystore::{AccountKeyList, LoadAccountKeysArgs};
use thelemail_mime::Party;

use super::error::SendError;
use super::external::{ExternalSendOptions, resolve_external_keys, send_external};
use super::internal::{
    ComposeInput, InternalSendOptions, SendingAccount, normalise_email, send_internal,
};
use super::keys::load_alias_keys;
use super::resolve::AcceptedKeys;
use crate::Core;
use crate::CoreEvent;
use crate::api::send::InternalSendResponse;
use crate::api::submission::SubmitMessageResponse;
use crate::api::{ApiError, Call};
use crate::recipient::{canonical, is_platform_address};
use crate::trust::enc::Approved;

const CLASSIFY_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipientClass {
    Internal,
    External,
}

#[derive(Debug, Clone, Default)]
pub struct DispatchOptions {
    pub accepted_keys: AcceptedKeys,
    pub approved: Option<HashMap<String, Approved>>,
    pub delivered: Delivered,
}

#[derive(Debug, Clone, Default)]
pub struct Delivered(Arc<Mutex<Option<(u64, InternalSendResponse)>>>);

impl Delivered {
    pub fn forget(&self) {
        *self.0.lock().expect("delivered") = None;
    }

    fn take_for(&self, leg: u64) -> Option<InternalSendResponse> {
        let held = self.0.lock().expect("delivered");
        held.as_ref()
            .filter(|(at, _)| *at == leg)
            .map(|(_, sent)| sent.clone())
    }

    fn record(&self, leg: u64, sent: &InternalSendResponse) {
        *self.0.lock().expect("delivered") = Some((leg, sent.clone()));
    }
}

fn internal_leg(input: &ComposeInput, internal: &HashSet<String>) -> u64 {
    let mut h = DefaultHasher::new();
    internal.iter().collect::<BTreeSet<_>>().hash(&mut h);
    (
        &input.subject,
        &input.body,
        &input.body_html,
        &input.from_email,
        &input.from_alias_id,
        &input.in_reply_to_message_id,
    )
        .hash(&mut h);
    for a in &input.attachments {
        (&a.filename, &a.content_type, a.bytes.as_slice()).hash(&mut h);
    }
    h.finish()
}

type ClassCache = Mutex<HashMap<(String, String), (RecipientClass, Instant)>>;

fn cache() -> &'static ClassCache {
    static CACHE: OnceLock<ClassCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub async fn classify_address(
    core: &Arc<Core>,
    account_id: &str,
    address: &str,
) -> Result<RecipientClass, SendError> {
    let email = normalise_email(address);
    let key = (account_id.to_owned(), email.clone());
    if let Some((class, at)) = cache().lock().expect("classify cache").get(&key)
        && at.elapsed() < CLASSIFY_TTL
    {
        return Ok(*class);
    }
    let class = match crate::api::directory::lookup(
        core.api(),
        account_id,
        &canonical(&email),
        Default::default(),
    )
    .await
    {
        Ok(_) => RecipientClass::Internal,
        Err(ApiError::NotFound(_)) if is_platform_address(&email) => {
            return Err(SendError::RecipientUnknown { address: email });
        }
        Err(ApiError::NotFound(_)) => RecipientClass::External,
        Err(e) => return Err(SendError::from_api(&e)),
    };
    cache()
        .lock()
        .expect("classify cache")
        .insert(key, (class, Instant::now()));
    Ok(class)
}

pub(crate) async fn reload_account_keys(
    core: &Arc<Core>,
    account_id: &str,
) -> Result<(), SendError> {
    let list: AccountKeyList = core
        .api()
        .json(account_id, Call::get("/v1/me/keys"))
        .await
        .map_err(|e| SendError::from_api(&e))?;
    let args = LoadAccountKeysArgs::from_list(account_id, list);
    crate::keystore::load_account_keys(core, args)
        .await
        .map(|_| ())
        .map_err(|_| SendError::Locked { alias: false })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub message_id: String,
    pub scheduled_at: Option<String>,
    pub scheduled_send_id: Option<String>,
}

impl From<InternalSendResponse> for Sent {
    fn from(r: InternalSendResponse) -> Self {
        Self {
            message_id: r.message_id,
            scheduled_at: r.scheduled_at,
            scheduled_send_id: r.scheduled_send_id,
        }
    }
}

impl From<SubmitMessageResponse> for Sent {
    fn from(r: SubmitMessageResponse) -> Self {
        Self {
            message_id: r.message_id,
            scheduled_at: r.scheduled_at,
            scheduled_send_id: r.scheduled_send_id,
        }
    }
}

async fn send_mixed(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &DispatchOptions,
    classes: &HashMap<String, RecipientClass>,
) -> Result<Sent, SendError> {
    if input.scheduled_at.as_deref().is_some_and(|s| !s.is_empty()) {
        return Err(SendError::ScheduleUnsupported);
    }
    let internal: HashSet<String> = classes
        .iter()
        .filter(|(_, c)| **c == RecipientClass::Internal)
        .map(|(a, _)| a.clone())
        .collect();
    let external_only = |list: &[Party]| -> Vec<Party> {
        list.iter()
            .filter(|p| {
                classes.get(&normalise_email(&p.address)) == Some(&RecipientClass::External)
            })
            .cloned()
            .collect()
    };
    let to = external_only(&input.to);
    let cc = external_only(&input.cc);
    let bcc = external_only(&input.bcc);
    let everyone: Vec<Party> = to.iter().chain(&cc).chain(&bcc).cloned().collect();
    let resolved =
        resolve_external_keys(core, &account.account_id, &everyone, opts.approved.as_ref()).await?;
    let leg = internal_leg(input, &internal);
    let sent = match opts.delivered.take_for(leg) {
        Some(sent) => sent,
        None => {
            let sent = send_internal(
                core,
                account,
                input,
                &InternalSendOptions {
                    accepted_keys: opts.accepted_keys.clone(),
                    deliver_only: Some(internal),
                },
            )
            .await?;
            opts.delivered.record(leg, &sent);
            sent
        }
    };
    send_external(
        core,
        account,
        &ComposeInput {
            to,
            cc,
            bcc,
            ..input.clone()
        },
        &ExternalSendOptions {
            approved: None,
            resolved: Some(resolved),
            sent_message_id: Some(sent.message_id.clone()),
        },
    )
    .await?;
    opts.delivered.forget();
    Ok(sent.into())
}

async fn dispatch_once(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &DispatchOptions,
) -> Result<Sent, SendError> {
    let all: Vec<String> = input
        .to
        .iter()
        .chain(&input.cc)
        .chain(&input.bcc)
        .map(|p| normalise_email(&p.address))
        .collect();
    if all.is_empty() {
        return Err(SendError::NoRecipients);
    }
    let mut unique: Vec<String> = Vec::new();
    for a in all {
        if !unique.contains(&a) {
            unique.push(a);
        }
    }
    let found = join_all(
        unique
            .iter()
            .map(|address| classify_address(core, &account.account_id, address)),
    )
    .await;
    let mut classes: HashMap<String, RecipientClass> = HashMap::new();
    for (address, class) in unique.iter().zip(found) {
        classes.insert(address.clone(), class?);
    }
    if let Some(address) = unique.iter().find(|a| {
        classes.get(*a) == Some(&RecipientClass::External)
            && (opts.approved.as_ref().and_then(|m| m.get(*a)) == Some(&Approved::Internal)
                || crate::directory::has_pin(core, &account.account_id, &canonical(a)))
    }) {
        return Err(SendError::EncryptionDowngrade {
            address: address.clone(),
        });
    }
    let has_internal = classes.values().any(|c| *c == RecipientClass::Internal);
    let has_external = classes.values().any(|c| *c == RecipientClass::External);
    if has_internal && has_external {
        return send_mixed(core, account, input, opts, &classes).await;
    }
    if has_external {
        return send_external(
            core,
            account,
            input,
            &ExternalSendOptions {
                approved: opts.approved.clone(),
                resolved: None,
                sent_message_id: None,
            },
        )
        .await
        .map(Sent::from);
    }
    send_internal(
        core,
        account,
        input,
        &InternalSendOptions {
            accepted_keys: opts.accepted_keys.clone(),
            deliver_only: None,
        },
    )
    .await
    .map(Sent::from)
}

pub async fn dispatch_send(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &DispatchOptions,
) -> Result<Sent, SendError> {
    crate::policy::allow_send(core)
        .await
        .map_err(|_| SendError::PolicyPaused)?;
    let sent = match dispatch_once(core, account, input, opts).await {
        Err(SendError::AliasKeyStale) if input.from_alias_id.is_some() => {
            load_alias_keys(core, &account.account_id).await?;
            dispatch_once(core, account, input, opts).await
        }
        Err(SendError::AccountKeyStale) => {
            reload_account_keys(core, &account.account_id).await?;
            dispatch_once(core, account, input, opts).await
        }
        other => other,
    }?;
    core.emit(CoreEvent::MailboxChanged {
        account_id: account.account_id.clone(),
    });
    Ok(sent)
}
