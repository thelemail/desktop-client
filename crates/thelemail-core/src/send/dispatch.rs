use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use thelemail_keystore::{AccountKeyList, LoadAccountKeysArgs};

use super::error::SendError;
use super::internal::{
    ComposeInput, InternalSendOptions, SendingAccount, normalise_email, send_internal,
};
use super::keys::load_alias_keys;
use super::resolve::AcceptedKeys;
use crate::Core;
use crate::CoreEvent;
use crate::api::send::InternalSendResponse;
use crate::api::{ApiError, Call};
use crate::recipient::canonical;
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
    pub approved: HashMap<String, Approved>,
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
    let class =
        match crate::api::directory::lookup(core.api(), account_id, &canonical(&email), None, None)
            .await
        {
            Ok(_) => RecipientClass::Internal,
            Err(ApiError::NotFound(_)) => RecipientClass::External,
            Err(e) => return Err(SendError::from_api(&e)),
        };
    cache()
        .lock()
        .expect("classify cache")
        .insert(key, (class, Instant::now()));
    Ok(class)
}

async fn reload_account_keys(core: &Arc<Core>, account_id: &str) -> Result<(), SendError> {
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

async fn dispatch_once(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &DispatchOptions,
) -> Result<InternalSendResponse, SendError> {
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
    let mut external: Vec<String> = Vec::new();
    for address in &unique {
        if classify_address(core, &account.account_id, address).await? == RecipientClass::External {
            external.push(address.clone());
        }
    }
    if let Some(address) = external
        .iter()
        .find(|a| opts.approved.get(*a) == Some(&Approved::Internal))
    {
        return Err(SendError::EncryptionDowngrade {
            address: address.clone(),
        });
    }
    if !external.is_empty() {
        return Err(SendError::ExternalUnsupported {
            addresses: external,
        });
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
}

pub async fn dispatch_send(
    core: &Arc<Core>,
    account: &SendingAccount,
    input: &ComposeInput,
    opts: &DispatchOptions,
) -> Result<InternalSendResponse, SendError> {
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
