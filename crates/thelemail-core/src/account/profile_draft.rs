use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use futures_util::future::{BoxFuture, join_all};
use tokio::sync::watch;

use super::draft::{Draft, Participant};
use crate::Core;
use crate::api::ApiError;
use crate::api::me::{Me, UpdateMe};
use crate::compose::signature::{OpenedImage, SignatureDoc};
use crate::compose::signature_edit::{
    self, EditError, EditableSignatures, Opened, Saved, SignatureDraft, Target,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureAddress {
    pub id: String,
    pub alias_id: Option<String>,
}

pub trait ProfileBackend: Send + Sync + 'static {
    fn update(&self, account_id: &str, input: UpdateMe)
    -> BoxFuture<'static, Result<(), ApiError>>;
    fn save_signature(
        &self,
        account_id: &str,
        address: SignatureAddress,
        draft: SignatureDraft,
        exists: bool,
    ) -> BoxFuture<'static, Result<Saved, EditError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerSignature {
    pub opened: Opened,
    pub enabled: bool,
    pub append_on_reply: bool,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureView {
    pub draft: SignatureDraft,
    pub locked: bool,
    pub stored: bool,
    pub unsaved: bool,
}

struct Pending<T> {
    value: T,
    generation: u64,
}

#[derive(Default)]
struct Inner {
    server_name: Option<String>,
    server_reply: Option<String>,
    server_signatures: Option<HashMap<String, ServerSignature>>,
    name: Option<Pending<String>>,
    reply: Option<Pending<Option<String>>>,
    signatures: HashMap<String, Pending<(SignatureAddress, SignatureDraft)>>,
    images: Vec<(String, OpenedImage)>,
    generation: u64,
}

impl Inner {
    fn name_dirty(&self) -> bool {
        self.name
            .as_ref()
            .is_some_and(|p| p.value.trim() != self.server_name.as_deref().unwrap_or("").trim())
    }

    fn reply_dirty(&self) -> bool {
        self.reply
            .as_ref()
            .is_some_and(|p| p.value != self.server_reply)
    }

    fn next(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }
}

pub struct ProfileDraft {
    account_id: String,
    backend: Arc<dyn ProfileBackend>,
    draft: Weak<Draft>,
    this: Weak<ProfileDraft>,
    inner: Mutex<Inner>,
    version: watch::Sender<u64>,
}

fn empty_draft() -> SignatureDraft {
    SignatureDraft {
        mode: Default::default(),
        source: String::new(),
        body_html: String::new(),
        enabled: true,
        append_on_reply: true,
    }
}

fn draft_of(server: &ServerSignature) -> SignatureDraft {
    let doc = match &server.opened {
        Opened::Doc(doc) => doc.clone(),
        Opened::Locked | Opened::Unreadable => SignatureDoc::default(),
    };
    SignatureDraft {
        mode: doc.mode,
        source: doc.source,
        body_html: doc.body_html,
        enabled: server.enabled,
        append_on_reply: server.append_on_reply,
    }
}

impl ProfileDraft {
    pub fn new(
        account_id: impl Into<String>,
        backend: Arc<dyn ProfileBackend>,
        draft: &Arc<Draft>,
    ) -> Arc<Self> {
        let (version, _) = watch::channel(0);
        let profile = Arc::new_cyclic(|this| Self {
            account_id: account_id.into(),
            backend,
            draft: Arc::downgrade(draft),
            this: this.clone(),
            inner: Mutex::default(),
            version,
        });
        draft.attach(profile.clone());
        profile
    }

    pub fn for_core(
        core: &Arc<Core>,
        account_id: impl Into<String>,
        draft: &Arc<Draft>,
    ) -> Arc<Self> {
        Self::new(
            account_id,
            Arc::new(CoreProfileBackend(core.clone())),
            draft,
        )
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().expect("profile draft")
    }

    fn changed(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    fn edited(&self) {
        self.changed();
        if let Some(draft) = self.draft.upgrade() {
            draft.schedule_autosave();
        }
    }

    pub fn sync_me(&self, me: &Me) {
        let changed = {
            let mut inner = self.lock();
            let name = Some(me.full_name.clone());
            let reply = me.default_reply_address_id.clone();
            let changed = inner.server_name != name || inner.server_reply != reply;
            inner.server_name = name;
            inner.server_reply = reply;
            changed
        };
        if changed {
            self.changed();
        }
    }

    pub fn sync_signatures(&self, signatures: EditableSignatures) {
        {
            let mut inner = self.lock();
            inner.server_signatures = Some(
                signatures
                    .list
                    .into_iter()
                    .map(|s| {
                        (
                            s.address_id,
                            ServerSignature {
                                opened: s.opened,
                                enabled: s.enabled,
                                append_on_reply: s.append_on_reply,
                                updated_at: s.updated_at,
                            },
                        )
                    })
                    .collect(),
            );
            inner.images.extend(signatures.images);
        }
        self.changed();
    }

    pub fn signatures_loaded(&self) -> bool {
        self.lock().server_signatures.is_some()
    }

    pub fn take_images(&self) -> Vec<(String, OpenedImage)> {
        std::mem::take(&mut self.lock().images)
    }

    pub fn name(&self) -> Option<String> {
        let inner = self.lock();
        match &inner.name {
            Some(p) => Some(p.value.clone()),
            None => inner.server_name.clone(),
        }
    }

    pub fn reply(&self) -> Option<String> {
        let inner = self.lock();
        match &inner.reply {
            Some(p) => p.value.clone(),
            None => inner.server_reply.clone(),
        }
    }

    pub fn signature(&self, address_id: &str) -> Option<SignatureView> {
        let inner = self.lock();
        let servers = inner.server_signatures.as_ref()?;
        let server = servers.get(address_id);
        let locked = server.is_some_and(|s| !matches!(s.opened, Opened::Doc(_)));
        let view = match inner.signatures.get(address_id) {
            Some(p) => SignatureView {
                draft: p.value.1.clone(),
                locked,
                stored: server.is_some(),
                unsaved: true,
            },
            None => SignatureView {
                draft: server.map_or_else(empty_draft, draft_of),
                locked,
                stored: server.is_some(),
                unsaved: false,
            },
        };
        Some(view)
    }

    pub fn signature_version(&self, address_id: &str) -> Option<String> {
        let inner = self.lock();
        inner
            .server_signatures
            .as_ref()?
            .get(address_id)
            .map(|s| s.updated_at.clone())
    }

    pub fn set_name(&self, name: String) {
        {
            let mut inner = self.lock();
            let generation = inner.next();
            inner.name = Some(Pending {
                value: name,
                generation,
            });
        }
        self.edited();
    }

    pub fn set_reply(&self, reply: Option<String>) {
        {
            let mut inner = self.lock();
            let generation = inner.next();
            inner.reply = Some(Pending {
                value: reply,
                generation,
            });
        }
        self.edited();
    }

    pub fn set_signature(&self, address: SignatureAddress, draft: SignatureDraft) {
        {
            let mut inner = self.lock();
            let locked = inner
                .server_signatures
                .as_ref()
                .and_then(|s| s.get(&address.id))
                .is_some_and(|s| !matches!(s.opened, Opened::Doc(_)));
            if locked {
                return;
            }
            let stored = inner
                .server_signatures
                .as_ref()
                .and_then(|s| s.get(&address.id))
                .map(draft_of);
            if stored.as_ref() == Some(&draft) {
                let had = inner.signatures.remove(&address.id).is_some();
                drop(inner);
                if had {
                    self.changed();
                }
                return;
            }
            let generation = inner.next();
            inner.signatures.insert(
                address.id.clone(),
                Pending {
                    value: (address, draft),
                    generation,
                },
            );
        }
        self.edited();
    }

    async fn save_all(self: Arc<Self>) -> Result<(), ApiError> {
        let (profile, profile_gens, signatures) = {
            let inner = self.lock();
            let mut update = UpdateMe::default();
            let mut gens = (None, None);
            if inner.name_dirty()
                && let Some(p) = &inner.name
            {
                update.full_name = Some(p.value.trim().to_owned());
                gens.0 = Some(p.generation);
            }
            if inner.reply_dirty()
                && let Some(p) = &inner.reply
            {
                update.default_reply = Some(p.value.clone());
                gens.1 = Some(p.generation);
            }
            let servers = inner.server_signatures.as_ref();
            let signatures: Vec<_> = inner
                .signatures
                .iter()
                .map(|(id, p)| {
                    let exists = servers.is_some_and(|s| s.contains_key(id));
                    (p.value.0.clone(), p.value.1.clone(), exists, p.generation)
                })
                .collect();
            (update, gens, signatures)
        };
        let profile_save = async {
            if profile.is_empty() {
                return Ok(());
            }
            self.backend.update(&self.account_id, profile.clone()).await
        };
        let signature_saves = join_all(signatures.into_iter().map(
            |(address, draft, exists, generation)| {
                let save = self.backend.save_signature(
                    &self.account_id,
                    address.clone(),
                    draft.clone(),
                    exists,
                );
                async move { (address, draft, generation, save.await) }
            },
        ));
        let (profile_result, signature_results) =
            futures_util::join!(profile_save, signature_saves);
        let mut failed = None;
        {
            let mut inner = self.lock();
            match profile_result {
                Ok(()) => {
                    if let Some(name) = profile.full_name {
                        inner.server_name = Some(name);
                        if inner.name.as_ref().map(|p| p.generation) == profile_gens.0 {
                            inner.name = None;
                        }
                    }
                    if let Some(reply) = profile.default_reply {
                        inner.server_reply = reply;
                        if inner.reply.as_ref().map(|p| p.generation) == profile_gens.1 {
                            inner.reply = None;
                        }
                    }
                }
                Err(e) => failed = Some(e),
            }
            for (address, draft, generation, result) in signature_results {
                match result {
                    Ok(saved) => {
                        let current = inner
                            .signatures
                            .get(&address.id)
                            .is_some_and(|p| p.generation == generation);
                        if current {
                            inner.signatures.remove(&address.id);
                        }
                        let servers = inner.server_signatures.get_or_insert_with(HashMap::new);
                        match saved {
                            Saved::Stored {
                                updated_at,
                                enabled,
                                append_on_reply,
                                body_html,
                                images,
                            } => {
                                servers.insert(
                                    address.id.clone(),
                                    ServerSignature {
                                        opened: Opened::Doc(SignatureDoc {
                                            mode: draft.mode,
                                            source: draft.source,
                                            images: signature_edit::collect_images(&body_html),
                                            body_html,
                                            ..SignatureDoc::default()
                                        }),
                                        enabled,
                                        append_on_reply,
                                        updated_at,
                                    },
                                );
                                inner.images.extend(images);
                            }
                            Saved::Removed => {
                                servers.remove(&address.id);
                            }
                        }
                    }
                    Err(EditError::Api(e)) => failed = Some(e),
                    Err(_) => failed = Some(ApiError::Request),
                }
            }
        }
        self.changed();
        match failed {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Participant for ProfileDraft {
    fn dirty(&self) -> bool {
        let inner = self.lock();
        inner.name_dirty() || inner.reply_dirty() || !inner.signatures.is_empty()
    }

    fn save(&self) -> BoxFuture<'static, Result<(), ApiError>> {
        match self.this.upgrade() {
            Some(this) => Box::pin(this.save_all()),
            None => Box::pin(async { Ok(()) }),
        }
    }
}

struct CoreProfileBackend(Arc<Core>);

impl ProfileBackend for CoreProfileBackend {
    fn update(
        &self,
        account_id: &str,
        input: UpdateMe,
    ) -> BoxFuture<'static, Result<(), ApiError>> {
        let core = self.0.clone();
        let account_id = account_id.to_owned();
        Box::pin(async move { super::profile::update_profile(&core, &account_id, input).await })
    }

    fn save_signature(
        &self,
        account_id: &str,
        address: SignatureAddress,
        draft: SignatureDraft,
        exists: bool,
    ) -> BoxFuture<'static, Result<Saved, EditError>> {
        let core = self.0.clone();
        let account_id = account_id.to_owned();
        Box::pin(async move {
            let target = Target {
                account_id: &account_id,
                address_id: &address.id,
                alias_id: address.alias_id.as_deref(),
            };
            signature_edit::save(&core, &target, &draft, exists).await
        })
    }
}

#[cfg(test)]
mod tests;
