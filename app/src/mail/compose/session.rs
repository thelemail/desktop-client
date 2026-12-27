use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, ExternalPaths, FocusHandle, Image, ImageFormat,
    ImageSource, Subscription, Task, Window,
};
use thelemail_core::account::AccountSettings;
use thelemail_core::api::messages;
use thelemail_core::compose::contacts::{
    self, Contact, RecipientChip, add_chips, chips_from_input, suggest,
};
use thelemail_core::compose::forward::QuoteParts;
use thelemail_core::compose::identities::{
    AccountAddress, FromChoice, SendIdentity, address_by_email, choose_from, from_needs_choice,
    identity_options, send_identity_of,
};
use thelemail_core::compose::reply::{FORWARD_MODE, mode_name};
use thelemail_core::compose::signatures::{self, ComposeSignatures};
use thelemail_core::compose::threading::{ReplyThreadIds, reply_thread_headers, saved_thread_ids};
use thelemail_core::compose::upload;
use thelemail_core::drafts::doc::{
    self as draft, Bundle, Closing, DRAFT_DOC_VERSION, DraftAttachmentMeta, DraftDoc, DraftFrom,
    DraftLoad, DraftReply, DraftSaveFacts, DraftSaveStatus, closing, draft_save_status,
    is_worth_saving, may_close, new_draft_id, recipients,
};
use thelemail_core::drafts::pending::{self, Files, Local, Reopened};
use thelemail_core::drafts::{self as drafts_core};
use thelemail_core::send::block::{SendBlock, TrackedAttachment, dock_attention, send_block};
use thelemail_core::send::guards::SendGuard;
use thelemail_core::send::session::{GuardStep, SendSession};
use thelemail_core::send::{ComposeInput, SendError, SendingAccount, dispatch_send};
use thelemail_core::trust::RecipientBlock;
use thelemail_core::trust::enc::{EncStatus, EncStatusTracker, EncSummary, summarize};
use thelemail_core::{Core, addresses};
use thelemail_editor::{Quote, compose_body};
use thelemail_i18n::m;
use thelemail_mime::{Party, inside_mailbox};
use thelemail_render::Mailto;
use thelemail_ui::editor::{EditorEvent, Pasted, RichEditor};
use thelemail_ui::field::{
    RecipientEvent, RecipientInput, RecipientLock, RecipientSuggestion, RecipientToken,
};
use thelemail_ui::overlay::{LinkDialog, LinkDialogEvent};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use super::attachments::{Attachments, AttachmentsEvent};
use super::forward::ForwardState;
use super::reply::ReplyState;
use crate::language::Language;
use crate::leave::{self, Guard, Reason};
use crate::services::Services;

const AUTOSAVE_DELAY: Duration = Duration::from_millis(1500);
const LOCAL_COPY_DELAY: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    To,
    Cc,
    Bcc,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeEvent {
    Focus,
    Minimize,
    Expand(bool),
    Close,
    Pane(bool),
    Sent {
        scheduled_at: Option<String>,
        archive: bool,
    },
}

pub struct Compose {
    pub(super) account_id: String,
    pub(super) account_email: String,
    pub(super) full_name: Option<String>,
    pub(super) draft_id: Option<String>,
    pub(super) load: DraftLoad,
    saving: bool,
    failed: bool,
    again: bool,
    last_key: String,
    kept_key: Option<String>,
    bundle_sig: String,
    bundle_metas: Vec<DraftAttachmentMeta>,
    bundle_locked: bool,
    autosave: Option<Task<()>>,
    local_write: Option<Task<()>>,
    writes: Arc<tokio::sync::Mutex<()>>,
    waiters: Vec<oneshot::Sender<()>>,
    pub(super) closing: bool,
    pub(super) from_email: Option<String>,
    pub(super) pinned: Option<(String, String)>,
    pub(super) from_open: bool,
    pub(super) from_query: Entity<InputState>,
    pub(super) from_typed: (String, std::time::Instant),
    pub(super) from_cursor: Option<usize>,
    pub(super) to: Vec<RecipientChip>,
    pub(super) cc: Vec<RecipientChip>,
    pub(super) bcc: Vec<RecipientChip>,
    pub(super) show_cc: bool,
    pub(super) show_bcc: bool,
    pub(super) to_input: Entity<RecipientInput>,
    pub(super) cc_input: Entity<RecipientInput>,
    pub(super) bcc_input: Entity<RecipientInput>,
    pub(super) subject: Entity<InputState>,
    pub(super) editor: Entity<RichEditor>,
    pub(super) link: Entity<LinkDialog>,
    signatures: Option<ComposeSignatures>,
    seeded: bool,
    pub(super) signature_on: bool,
    signature_chosen: bool,
    pub(super) sending: bool,
    pub(super) session: SendSession,
    pub(super) warn: bool,
    pub(super) guards: Vec<SendGuard>,
    guarded: Option<Option<String>>,
    settling: bool,
    pub(super) send_menu: bool,
    pub(super) schedule: Option<Entity<super::schedule::SchedulePicker>>,
    pub(super) confirm_discard: bool,
    pub(super) enc: EncStatusTracker,
    pub(super) enc_open: bool,
    pub(super) attachments: Entity<Attachments>,
    editor_images: Arc<Mutex<HashMap<String, Arc<Image>>>>,
    pub(super) reply: Option<ReplyState>,
    pub(super) forward: Option<ForwardState>,
    pub(super) forward_from: Vec<String>,
    pub(super) focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
    pub(super) _tasks: Vec<Task<()>>,
}

impl EventEmitter<ComposeEvent> for Compose {}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

fn token_lock(status: EncStatus) -> Option<RecipientLock> {
    match status {
        EncStatus::Internal | EncStatus::Encrypted => Some(RecipientLock::Encrypted),
        EncStatus::Cleartext => Some(RecipientLock::Cleartext),
        EncStatus::Checking | EncStatus::Failed => None,
    }
}

fn image_format(content_type: &str) -> Option<ImageFormat> {
    match content_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        "image/svg+xml" => Some(ImageFormat::Svg),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/tiff" => Some(ImageFormat::Tiff),
        _ => None,
    }
}

impl Compose {
    fn relabel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if self.reply.is_some() {
            m::mail_compose_write_reply()
        } else if self.forward.is_some() {
            m::mail_compose_add_note()
        } else {
            m::mail_editor_placeholder()
        };
        self.editor.update(cx, |e, cx| {
            e.set_label(m::mail_editor_aria());
            e.set_placeholder(placeholder);
            cx.notify();
        });
        self.subject.update(cx, |s, cx| {
            s.set_placeholder(m::mail_compose_subject(), window, cx)
        });
        self.from_query.update(cx, |s, cx| {
            s.set_placeholder(m::mail_compose_from_filter(), window, cx)
        });
        let fields = [
            (&self.to_input, m::mail_recip_to(), "name@domain.com"),
            (
                &self.cc_input,
                m::mail_recip_cc(),
                m::mail_recip_add_people(),
            ),
            (
                &self.bcc_input,
                m::mail_recip_bcc(),
                m::mail_recip_add_people(),
            ),
        ];
        for (input, label, hint) in fields {
            input.update(cx, |i, cx| i.relabel(label, hint, window, cx));
        }
        cx.notify();
    }

    pub fn new(
        account_id: String,
        draft_id: Option<String>,
        prefill: Option<Mailto>,
        from: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::build(account_id, draft_id, None, window, cx);
        this.from_email = from;
        this.load_sources(cx);
        if let Some(prefill) = prefill {
            this.apply_mailto(prefill, window, cx);
        }
        if let Some(id) = this.draft_id.clone() {
            core(cx).drafts().claim(&this.account_id, &id);
            this.hydrate(id, window, cx);
        }
        this.to_input.update(cx, |i, cx| i.focus(window, cx));
        this
    }

    pub(super) fn build(
        account_id: String,
        draft_id: Option<String>,
        reply: Option<ReplyState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let core = core(cx);
        let profile = core.account().profile(&account_id).data().cloned();
        let account_email = profile
            .as_ref()
            .map(|p| p.email.clone())
            .unwrap_or_default();
        let full_name = profile
            .as_ref()
            .map(|p| p.full_name.clone())
            .filter(|n| !n.is_empty());
        let field = |id: &'static str,
                     label: String,
                     hint: String,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| RecipientInput::new(id, label, hint, inside_mailbox, window, cx))
        };
        let to_input = field(
            "compose-to",
            m::mail_recip_to().to_owned(),
            "name@domain.com".to_owned(),
            window,
            cx,
        );
        let cc_input = field(
            "compose-cc",
            m::mail_recip_cc().to_owned(),
            m::mail_recip_add_people().to_owned(),
            window,
            cx,
        );
        let bcc_input = field(
            "compose-bcc",
            m::mail_recip_bcc().to_owned(),
            m::mail_recip_add_people().to_owned(),
            window,
            cx,
        );
        let subject =
            cx.new(|cx| InputState::new(window, cx).placeholder(m::mail_compose_subject()));
        let from_query =
            cx.new(|cx| InputState::new(window, cx).placeholder(m::mail_compose_from_filter()));
        let editor_images: Arc<Mutex<HashMap<String, Arc<Image>>>> = Arc::default();
        let editor = cx.new(|cx| {
            let mut editor = RichEditor::new(thelemail_editor::Doc::default(), cx);
            editor.set_label(m::mail_editor_aria());
            editor.set_placeholder(m::mail_editor_placeholder());
            editor.set_accepts_attachments(true);
            let images = editor_images.clone();
            editor.set_image_source(Arc::new(move |key| {
                images
                    .lock()
                    .ok()?
                    .get(key)
                    .map(|img| ImageSource::Image(img.clone()))
            }));
            editor
        });
        let attachments = cx.new(|_| Attachments::new(account_id.clone()));
        let link = cx.new(|cx| LinkDialog::new("compose-link", window, cx));
        let enc = EncStatusTracker::new(core.clone(), account_id.clone());
        let mut subscriptions = vec![
            cx.subscribe_in(&to_input, window, |this, _, e, w, cx| {
                this.on_recipient(Field::To, e, w, cx)
            }),
            cx.subscribe_in(&cc_input, window, |this, _, e, w, cx| {
                this.on_recipient(Field::Cc, e, w, cx)
            }),
            cx.subscribe_in(&bcc_input, window, |this, _, e, w, cx| {
                this.on_recipient(Field::Bcc, e, w, cx)
            }),
            cx.subscribe_in(&subject, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.touched(cx);
                }
            }),
            cx.subscribe_in(
                &from_query,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.from_cursor = None;
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } => {
                        if let Some(first) = this.sender_shown(cx).into_iter().next() {
                            this.pick_from(&first.email, window, cx);
                        }
                    }
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &editor,
                window,
                |this, _, event: &EditorEvent, window, cx| match event {
                    EditorEvent::LinkRequested(current) => {
                        let current = current.clone();
                        this.link
                            .update(cx, |link, cx| link.show(current, window, cx));
                    }
                    EditorEvent::Changed => {
                        let cids = this.editor.read(cx).editor().doc().inline_content_ids();
                        this.attachments
                            .update(cx, |a, cx| a.keep_inline(&cids, cx));
                        this.reattach_inline(&cids, cx);
                        this.touched(cx);
                    }
                    EditorEvent::Pasted(Pasted::Files(paths)) => {
                        let paths = paths.clone();
                        this.attachments.update(cx, |a, cx| a.add_paths(paths, cx));
                    }
                    EditorEvent::Pasted(Pasted::Image(image)) => this.paste_image(image, cx),
                    EditorEvent::PastedMarkup { .. } => {}
                },
            ),
            cx.subscribe(
                &attachments,
                |this, _, event: &AttachmentsEvent, cx| match event {
                    AttachmentsEvent::Changed => this.touched(cx),
                    AttachmentsEvent::InlineRemoved(cid) => {
                        let cid = cid.clone();
                        this.editor.update(cx, |editor, cx| {
                            editor.edit(cx, |e| {
                                e.remove_inline_image(&cid);
                            })
                        });
                    }
                },
            ),
            cx.subscribe_in(
                &link,
                window,
                |this, _, event: &LinkDialogEvent, window, cx| {
                    this.editor.update(cx, |editor, cx| {
                        if let LinkDialogEvent::Apply(value) = event {
                            editor.edit(cx, |e| e.apply_link(value));
                        }
                        editor.focus(window, cx);
                    });
                    cx.notify();
                },
            ),
        ];
        let mut watch = enc.subscribe();
        let enc_task = cx.spawn(async move |this, cx| {
            while watch.changed().await.is_ok() {
                if this.update(cx, |this, cx| this.sync_tokens(cx)).is_err() {
                    break;
                }
            }
        });
        subscriptions.push(
            cx.observe_global_in::<Language>(window, |this, window, cx| this.relabel(window, cx)),
        );
        let weak = cx.entity().downgrade();
        let settle_weak = weak.clone();
        let focus_weak = weak.clone();
        subscriptions.push(leave::hold(
            Guard {
                pending: Box::new({
                    let weak = weak.clone();
                    move |cx| weak.upgrade().is_some_and(|c| c.read(cx).holds(cx))
                }),
                settle: Box::new(move |cx| {
                    let Some(entity) = settle_weak.upgrade() else {
                        return Task::ready(true);
                    };
                    let rx = entity.update(cx, |c, cx| c.settle(cx));
                    let weak = entity.downgrade();
                    cx.spawn(async move |cx| {
                        let _ = rx.await;
                        weak.read_with(cx, |c, cx| c.may_close(cx) && !c.uploading(cx))
                            .unwrap_or(true)
                    })
                }),
                reason: Box::new({
                    let weak = weak.clone();
                    move |cx| match weak.upgrade() {
                        Some(c) if c.read(cx).sending => Reason::Sending,
                        Some(c) if c.read(cx).uploading(cx) => Reason::Uploading,
                        Some(c) if c.read(cx).reply.is_some() => Reason::ReplyUnsaved,
                        _ => Reason::DraftUnsaved,
                    }
                }),
                focus: Some(Box::new(move |cx| {
                    if let Some(entity) = focus_weak.upgrade() {
                        entity.update(cx, |_, cx| cx.emit(ComposeEvent::Focus));
                    }
                })),
            },
            cx,
        ));
        cx.on_release(|this: &mut Self, cx| this.flush_on_release(cx))
            .detach();
        let focus = cx.focus_handle();
        let opened = draft_id.is_some();
        Self {
            account_id,
            account_email,
            full_name,
            draft_id,
            load: if opened {
                DraftLoad::Loading
            } else {
                DraftLoad::Ready
            },
            saving: false,
            failed: false,
            again: false,
            last_key: String::new(),
            kept_key: None,
            bundle_sig: String::new(),
            bundle_metas: Vec::new(),
            bundle_locked: false,
            autosave: None,
            local_write: None,
            writes: Arc::default(),
            waiters: Vec::new(),
            closing: false,
            from_email: None,
            pinned: None,
            from_open: false,
            from_query,
            from_typed: (String::new(), std::time::Instant::now()),
            from_cursor: None,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            show_cc: false,
            show_bcc: false,
            to_input,
            cc_input,
            bcc_input,
            subject,
            editor,
            link,
            signatures: None,
            seeded: opened,
            signature_on: false,
            signature_chosen: false,
            sending: false,
            session: SendSession::new(),
            warn: false,
            guards: Vec::new(),
            guarded: None,
            settling: false,
            send_menu: false,
            schedule: None,
            confirm_discard: false,
            enc,
            enc_open: false,
            attachments,
            editor_images,
            reply,
            forward: None,
            forward_from: Vec::new(),
            focus,
            _subscriptions: subscriptions,
            _tasks: vec![enc_task],
        }
    }

    pub(super) fn runtime(cx: &App) -> tokio::runtime::Handle {
        cx.global::<Services>().runtime().clone()
    }

    pub(super) fn load_sources(&mut self, cx: &mut Context<Self>) {
        let core = core(cx);
        let runtime = Self::runtime(cx);
        let id = self.account_id.clone();
        let work = runtime.spawn({
            let core = core.clone();
            let id = id.clone();
            async move {
                if core.addresses().get(&id).data().is_none() {
                    addresses::load(&core, &id).await;
                }
                if core.contacts().get(&id).is_none() {
                    contacts::load(&core, &id).await;
                }
                signatures::load(&core, &id).await.ok()
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let Ok(sigs) = work.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.init_reply_from(cx);
                this.init_forward_from(cx);
                if let Some(sigs) = sigs {
                    this.install_signatures(sigs, cx);
                }
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }

    fn install_signatures(&mut self, sigs: ComposeSignatures, cx: &mut Context<Self>) {
        let images: Vec<(String, Arc<Image>)> = sigs
            .images
            .iter()
            .filter_map(|(key, img)| {
                let format = image_format(&img.content_type)?;
                Some((
                    key.clone(),
                    Arc::new(Image::from_bytes(format, img.bytes.clone())),
                ))
            })
            .collect();
        if let Ok(mut map) = self.editor_images.lock() {
            map.extend(images);
        }
        self.editor.update(cx, |_, cx| cx.notify());
        self.signatures = Some(sigs);
        self.seed_signature(cx);
    }

    fn reply_kind(&self) -> bool {
        self.reply.is_some() || self.forward.is_some()
    }

    fn current_address_id(&self, cx: &App) -> Option<String> {
        let ident = self.ident(cx);
        address_by_email(&self.addresses(cx), &ident.email).map(|a| a.id.clone())
    }

    fn seed_signature(&mut self, cx: &mut Context<Self>) {
        if self.seeded || self.load != DraftLoad::Ready {
            return;
        }
        let Some(sigs) = self.signatures.as_ref() else {
            return;
        };
        let Some(address) = self.current_address_id(cx) else {
            return;
        };
        if let Some(body) = sigs.effective_for(Some(&address), self.reply_kind()) {
            let body = body.to_owned();
            self.signature_on = self.seed_with(&body, cx);
        }
        self.seeded = true;
        cx.notify();
    }

    fn seed_with(&mut self, body: &str, cx: &mut Context<Self>) -> bool {
        self.editor.update(cx, |e, cx| {
            e.edit(cx, |ed| {
                ed.seed_signature(body);
            });
            e.editor().has_signature()
        })
    }

    pub(super) fn signature_body(&self, cx: &App) -> String {
        let address = self.current_address_id(cx);
        self.signatures
            .as_ref()
            .map(|s| s.body_for(address.as_deref()).to_owned())
            .unwrap_or_default()
    }

    pub(super) fn toggle_signature(
        &mut self,
        next: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.signature_chosen = true;
        self.signature_on = next;
        let body = self.signature_body(cx);
        self.editor.update(cx, |e, cx| {
            e.focus(window, cx);
            e.edit(cx, |ed| {
                if next {
                    ed.insert_signature(&body);
                } else {
                    ed.remove_signature();
                }
            });
        });
        cx.notify();
    }

    fn apply_mailto(&mut self, mailto: Mailto, window: &mut Window, cx: &mut Context<Self>) {
        let list = |items: &[String]| -> Vec<RecipientChip> {
            items
                .iter()
                .flat_map(|a| chips_from_input(a, &[]))
                .collect()
        };
        add_chips(&mut self.to, list(&mailto.to));
        add_chips(&mut self.cc, list(&mailto.cc));
        add_chips(&mut self.bcc, list(&mailto.bcc));
        self.show_cc = !self.cc.is_empty();
        self.show_bcc = !self.bcc.is_empty();
        if let Some(subject) = mailto.subject.filter(|s| !s.is_empty()) {
            self.subject
                .update(cx, |s, cx| s.set_value(subject, window, cx));
        }
        if let Some(body) = mailto.body.filter(|b| !b.is_empty()) {
            let html = thelemail_render::plain_to_html(&body);
            self.editor.update(cx, |e, cx| e.set_html(&html, cx));
        }
        self.sync_tokens(cx);
    }

    pub(super) fn hydrate(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.load = DraftLoad::Loading;
        let core = core(cx);
        let account = self.account_id.clone();
        let work =
            Self::runtime(cx).spawn(async move { pending::reopen(&core, &account, &id).await });
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(reopened)) => this.restore(reopened, window, cx),
                _ => {
                    this.load = DraftLoad::Failed;
                    cx.notify();
                }
            })
            .ok();
        });
        self._tasks.push(task);
    }

    fn restore(&mut self, reopened: Reopened, window: &mut Window, cx: &mut Context<Self>) {
        let Reopened {
            doc,
            files,
            unsaved,
        } = reopened;
        let chips = |list: &[draft::DraftRecipient]| -> Vec<RecipientChip> {
            list.iter()
                .map(|r| RecipientChip::from_party(r.name.as_deref(), &r.address))
                .collect()
        };
        self.to = chips(&doc.to);
        self.cc = chips(&doc.cc);
        self.bcc = chips(&doc.bcc);
        self.show_cc = !self.cc.is_empty();
        self.show_bcc = !self.bcc.is_empty();
        self.from_email = Some(doc.from.email.clone());
        self.pinned = Some((doc.from.email.clone(), doc.from.name.clone()));
        if let Some(reply) = self.reply.as_mut() {
            reply.ident_init = true;
            reply.quote_removed = doc
                .reply
                .as_ref()
                .and_then(|r| r.quote_removed)
                .unwrap_or(false);
        }
        if let Some(link) = doc
            .reply
            .as_ref()
            .filter(|r| r.mode == FORWARD_MODE && self.reply.is_none())
        {
            self.reopen_forward(
                link.source.clone(),
                link.seed.clone(),
                link.quote_removed.unwrap_or(false),
                window,
                cx,
            );
        }
        let saved = saved_thread_ids(
            doc.in_reply_to_message_id.as_deref(),
            doc.in_reply_to_header.as_deref(),
            doc.references.as_deref().unwrap_or_default(),
        );
        let ids = match (&mut self.reply, &mut self.forward) {
            (Some(r), _) => Some(&mut r.ids),
            (None, Some(f)) => Some(&mut f.ids),
            _ => None,
        };
        if let (Some(ids), Some(saved)) = (ids, saved) {
            ids.get_or_insert(saved);
        }
        self.bundle_metas = doc.attachments.clone();
        match files {
            Files::None => {}
            Files::Saved(sources) => {
                self.show_inline(&sources);
                self.attachments.update(cx, |a, cx| a.restore(sources, cx));
                self.bundle_sig = self.attachments.read(cx).sig();
            }
            Files::Unsaved { files, sources } => {
                self.show_inline(&sources);
                self.attachments
                    .update(cx, |a, cx| a.restore_paths(files, sources, cx));
            }
            Files::Unrestored(names) => {
                self.bundle_locked = true;
                let text = m::mail_compose_restore_att_failed(names.join(", "));
                self.attachments.update(cx, |a, cx| a.set_error(text, cx));
            }
        }
        let subject = doc.subject.clone();
        self.subject
            .update(cx, |s, cx| s.set_value(subject, window, cx));
        let html = doc.body_html.clone();
        self.editor.update(cx, |e, cx| e.set_html(&html, cx));
        self.signature_on = self.editor.read(cx).editor().has_signature();
        self.signature_chosen = true;
        self.load = DraftLoad::Ready;
        self.last_key = if unsaved { String::new() } else { self.key(cx) };
        self.sync_tokens(cx);
        self.sync_presence(cx);
        if self.reply.as_ref().is_some_and(|r| r.focus) {
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        }
        if unsaved {
            self.schedule_save(cx);
        }
    }

    fn show_inline(&self, sources: &[upload::Source]) {
        let Ok(mut images) = self.editor_images.lock() else {
            return;
        };
        for source in sources {
            if let (Some(cid), Some(format)) = (
                source.content_id.as_ref(),
                image_format(&source.content_type),
            ) {
                images.insert(
                    format!("cid:{cid}"),
                    Arc::new(Image::from_bytes(format, source.bytes.as_ref().clone())),
                );
            }
        }
    }

    pub(super) fn retry_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.draft_id.clone() {
            self.hydrate(id, window, cx);
        }
    }

    pub(super) fn addresses(&self, cx: &App) -> Vec<AccountAddress> {
        core(cx)
            .addresses()
            .get(&self.account_id)
            .data()
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn contacts(&self, cx: &App) -> Arc<Vec<Contact>> {
        core(cx)
            .contacts()
            .get(&self.account_id)
            .unwrap_or_default()
    }

    pub(super) fn options(&self, cx: &App) -> Vec<SendIdentity> {
        identity_options(
            &self.addresses(cx),
            self.full_name.as_deref(),
            &self.account_email,
        )
    }

    pub(super) fn user_identity(&self) -> SendIdentity {
        identity_options(&[], self.full_name.as_deref(), &self.account_email)
            .into_iter()
            .next()
            .expect("fallback identity")
    }

    pub(super) fn choice(&self, cx: &App) -> FromChoice {
        choose_from(&self.options(cx), self.from_email.as_deref())
    }

    pub(super) fn ident(&self, cx: &App) -> SendIdentity {
        self.choice(cx)
            .identity
            .unwrap_or_else(|| self.user_identity())
    }

    pub(super) fn no_sender(&self, cx: &App) -> bool {
        self.choice(cx).identity.is_none()
    }

    pub(super) fn revoked(&self, cx: &App) -> Option<(String, String)> {
        let choice = self.choice(cx);
        let addresses = self.addresses(cx);
        let gone = from_needs_choice(
            &choice,
            self.pinned.as_ref().map(|(e, _)| e.as_str()),
            |e| address_by_email(&addresses, e).is_some_and(|a| a.suspended),
        );
        if !gone {
            return None;
        }
        let gone = choice.unavailable?;
        if let Some((email, name)) = &self.pinned
            && email.eq_ignore_ascii_case(&gone)
        {
            return Some((email.clone(), name.clone()));
        }
        let name = address_by_email(&addresses, &gone)
            .map(|a| send_identity_of(a, self.full_name.as_deref()).name)
            .unwrap_or_else(|| gone.clone());
        Some((gone, name))
    }

    pub(super) fn sender_shown(&self, cx: &App) -> Vec<SendIdentity> {
        let q = self.from_query.read(cx).value().trim().to_lowercase();
        self.options(cx)
            .into_iter()
            .filter(|o| {
                q.is_empty()
                    || o.email.to_lowercase().contains(&q)
                    || o.name.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub(super) fn pick_from(&mut self, email: &str, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.options(cx);
        let name = options
            .iter()
            .find(|o| o.email == email)
            .map(|o| o.name.clone())
            .unwrap_or_else(|| email.to_owned());
        self.from_email = Some(email.to_owned());
        self.from_open = false;
        self.pinned = Some((email.to_owned(), name));
        self.from_query
            .update(cx, |q, cx| q.set_value("", window, cx));
        if self.draft_id.is_none() || self.load == DraftLoad::Ready {
            self.swap_signature(email, cx);
        }
        self.sync_presence(cx);
        self.touched(cx);
    }

    fn swap_signature(&mut self, email: &str, cx: &mut Context<Self>) {
        if self.load != DraftLoad::Ready {
            return;
        }
        let Some(address) = address_by_email(&self.addresses(cx), email).map(|a| a.id.clone())
        else {
            return;
        };
        let Some(sigs) = self.signatures.clone() else {
            return;
        };
        let body = sigs.body_for(Some(&address)).to_owned();
        if !self.seeded {
            if let Some(seed) = sigs.effective_for(Some(&address), self.reply_kind()) {
                let seed = seed.to_owned();
                self.signature_on = self.seed_with(&seed, cx);
            }
            self.seeded = true;
            return;
        }
        let keep = if self.signature_chosen {
            self.signature_on
        } else {
            sigs.effective_for(Some(&address), self.reply_kind())
                .is_some()
        };
        self.signature_on = keep && !body.trim().is_empty();
        let on = self.signature_on;
        self.editor.update(cx, |e, cx| {
            e.edit(cx, |ed| {
                if on {
                    ed.insert_signature(&body);
                } else {
                    ed.remove_signature();
                }
            })
        });
    }

    pub(super) fn chips(&self, field: Field) -> &Vec<RecipientChip> {
        match field {
            Field::To => &self.to,
            Field::Cc => &self.cc,
            Field::Bcc => &self.bcc,
        }
    }

    fn chips_mut(&mut self, field: Field) -> &mut Vec<RecipientChip> {
        match field {
            Field::To => &mut self.to,
            Field::Cc => &mut self.cc,
            Field::Bcc => &mut self.bcc,
        }
    }

    pub(super) fn input(&self, field: Field) -> &Entity<RecipientInput> {
        match field {
            Field::To => &self.to_input,
            Field::Cc => &self.cc_input,
            Field::Bcc => &self.bcc_input,
        }
    }

    fn on_recipient(
        &mut self,
        field: Field,
        event: &RecipientEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RecipientEvent::Commit { text, pick } => {
                let contacts = self.contacts(cx);
                let picked = pick.and_then(|i| {
                    suggest(&contacts, text, self.chips(field))
                        .into_iter()
                        .nth(i)
                });
                let next = match picked {
                    Some(contact) => vec![RecipientChip::from_contact(&contact)],
                    None => chips_from_input(text, &contacts),
                };
                add_chips(self.chips_mut(field), next);
                let input = self.input(field).clone();
                input.update(cx, |i, cx| {
                    i.clear_text(window, cx);
                    i.set_suggestions(Vec::new(), cx);
                });
                self.sync_tokens(cx);
                self.touched(cx);
            }
            RecipientEvent::Remove(index) => {
                let chips = self.chips_mut(field);
                if *index < chips.len() {
                    chips.remove(*index);
                }
                self.sync_tokens(cx);
                self.touched(cx);
            }
            RecipientEvent::RemoveLast => {
                self.chips_mut(field).pop();
                self.sync_tokens(cx);
                self.touched(cx);
            }
            RecipientEvent::Query(text) => {
                let contacts = self.contacts(cx);
                let hits: Vec<RecipientSuggestion> = suggest(&contacts, text, self.chips(field))
                    .into_iter()
                    .map(|c| RecipientSuggestion {
                        name: c.name.into(),
                        email: c.email.into(),
                    })
                    .collect();
                self.input(field)
                    .clone()
                    .update(cx, |i, cx| i.set_suggestions(hits, cx));
            }
            RecipientEvent::Focus | RecipientEvent::Blur => {}
        }
    }

    pub(super) fn valid_emails(&self) -> Vec<String> {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .filter(|c| c.valid)
            .map(|c| c.email.clone())
            .collect()
    }

    pub(super) fn sync_tokens(&mut self, cx: &mut Context<Self>) {
        let emails = self.valid_emails();
        self.attachments
            .update(cx, |a, _| a.set_recipients(emails.clone()));
        if !emails.is_empty() {
            let enc = self.enc.clone();
            let _guard = Self::runtime(cx).enter();
            enc.track(&emails);
        }
        for field in [Field::To, Field::Cc, Field::Bcc] {
            let tokens: Vec<RecipientToken> = self
                .chips(field)
                .iter()
                .map(|c| RecipientToken {
                    label: c.label().to_owned().into(),
                    email: c.email.clone().into(),
                    valid: c.valid,
                    known: c.known,
                    lock: c
                        .valid
                        .then(|| token_lock(self.enc.status_for(&c.email)))
                        .flatten(),
                })
                .collect();
            self.input(field)
                .clone()
                .update(cx, |i, cx| i.set_tokens(tokens, cx));
        }
        cx.notify();
    }

    pub(super) fn statuses(&self) -> Vec<Option<EncStatus>> {
        self.valid_emails()
            .iter()
            .map(|e| Some(self.enc.status_for(e)))
            .collect()
    }

    pub(super) fn summary(&self) -> EncSummary {
        summarize(&self.statuses())
    }

    pub(super) fn show_field(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        match field {
            Field::Cc => self.show_cc = true,
            Field::Bcc => self.show_bcc = true,
            Field::To => {}
        }
        let input = self.input(field).clone();
        input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub(super) fn hide_field(&mut self, field: Field, cx: &mut Context<Self>) {
        match field {
            Field::Cc => {
                self.cc.clear();
                self.show_cc = false;
            }
            Field::Bcc => {
                self.bcc.clear();
                self.show_bcc = false;
            }
            Field::To => {}
        }
        self.sync_tokens(cx);
        self.touched(cx);
    }

    pub(super) fn focus_to(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.to_input.update(cx, |i, cx| i.focus(window, cx));
    }

    pub(super) fn touched(&mut self, cx: &mut Context<Self>) {
        if !self.sending && self.session.error().is_some() {
            self.session.dismiss();
        }
        self.warn = false;
        self.schedule_save(cx);
        self.schedule_local(cx);
        cx.notify();
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        if self.load != DraftLoad::Ready || self.sending {
            return;
        }
        self.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |this, cx| {
                this.autosave = None;
                this.persist(cx);
            })
            .ok();
        }));
    }

    fn schedule_local(&mut self, cx: &mut Context<Self>) {
        if self.local_write.is_some() || self.load != DraftLoad::Ready {
            return;
        }
        self.local_write = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOCAL_COPY_DELAY).await;
            this.update(cx, |this, cx| {
                this.local_write = None;
                this.write_local(cx);
            })
            .ok();
        }));
    }

    fn stop_saving(&mut self) {
        self.autosave = None;
        self.local_write = None;
    }

    pub(super) fn subject_text(&self, cx: &App) -> String {
        self.subject.read(cx).value().to_string()
    }

    pub(super) fn title_line(&self, cx: &App) -> String {
        let subject = self.subject_text(cx);
        let trimmed = subject.trim();
        if trimmed.is_empty() {
            m::mail_compose_new_message().to_owned()
        } else {
            trimmed.to_owned()
        }
    }

    pub(super) fn tracked(&self, cx: &App) -> Vec<TrackedAttachment> {
        self.attachments.read(cx).tracked()
    }

    pub(super) fn uploading(&self, cx: &App) -> bool {
        self.attachments.read(cx).uploading()
    }

    pub(super) fn block(&self, cx: &App) -> Option<SendBlock> {
        let revoked = self.revoked(cx);
        send_block(
            self.no_sender(cx),
            revoked.as_ref().map(|(e, _)| e.as_str()),
            &self.tracked(cx),
        )
    }

    pub(super) fn attention(&self, cx: &App) -> Option<&'static str> {
        dock_attention(self.block(cx).as_ref())
    }

    pub(super) fn has_invalid(&self) -> bool {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .any(|c| !c.valid)
    }

    pub(super) fn can_send(&self, cx: &App) -> bool {
        !self.valid_emails().is_empty()
            && !self.has_invalid()
            && !self.sending
            && self.block(cx).is_none()
    }

    pub(super) fn body_sendable(&self, cx: &App) -> bool {
        self.forward.is_some() || compose_body(self.editor.read(cx).editor(), None).sendable
    }

    fn link_quote(&self) -> Option<&QuoteParts> {
        match (&self.reply, &self.forward) {
            (Some(r), _) if !r.quote_removed => r.quote.as_ref(),
            (None, Some(f)) if !f.quote_removed => f.quote.as_ref(),
            _ => None,
        }
    }

    fn link_ids(&self) -> Option<&ReplyThreadIds> {
        match (&self.reply, &self.forward) {
            (Some(r), _) => r.ids.as_ref(),
            (None, Some(f)) => f.ids.as_ref(),
            _ => None,
        }
    }

    fn link_seed(&self) -> Option<&str> {
        match (&self.reply, &self.forward) {
            (Some(r), _) => Some(&r.origin.seed_id),
            (None, Some(f)) => Some(&f.seed),
            _ => None,
        }
    }

    fn link_ref(&self) -> Option<DraftReply> {
        match (&self.reply, &self.forward) {
            (Some(r), _) => Some(DraftReply {
                source: r.origin.source_id.clone(),
                seed: r.origin.seed_id.clone(),
                mode: mode_name(r.mode).to_owned(),
                quote_removed: Some(r.quote_removed),
            }),
            (None, Some(f)) => Some(DraftReply {
                source: f.source.clone(),
                seed: f.seed.clone(),
                mode: FORWARD_MODE.to_owned(),
                quote_removed: Some(f.quote_removed),
            }),
            _ => None,
        }
    }

    pub(super) fn warning(&self, cx: &App) -> Option<String> {
        if !self.warn || self.can_send(cx) || self.sending {
            return None;
        }
        match self.block(cx) {
            Some(SendBlock::NoSender) => None,
            Some(block) => Some(thelemail_core::send::block::send_block_text(&block)),
            None if self.has_invalid() => Some(m::mail_compose_invalid_addresses().to_owned()),
            None => Some(m::mail_compose_need_recipient_and_body().to_owned()),
        }
    }

    pub(super) fn show_block(&mut self, cx: &mut Context<Self>) {
        self.warn = true;
        if let Some(SendBlock::From { .. }) = self.block(cx) {
            self.from_open = true;
        }
        cx.notify();
    }

    pub(super) fn settings(&self, cx: &App) -> AccountSettings {
        core(cx)
            .account()
            .settings(&self.account_id)
            .data()
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn run_send(
        &mut self,
        scheduled: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_menu = false;
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            cx.notify();
            return;
        }
        if !self.can_send(cx) || !self.body_sendable(cx) {
            if let Some(SendBlock::AttachmentFailed { id, .. }) = self.block(cx)
                && let Some(handle) = self.attachments.read(cx).retry_focus(&id)
            {
                window.focus(&handle, cx);
            }
            self.show_block(cx);
            return;
        }
        if self.settling {
            return;
        }
        let statuses = self.statuses();
        let composing = self.settings(cx).composing;
        let approvals = self.enc.approvals(&self.valid_emails());
        let subject = self.subject_text(cx);
        match self
            .session
            .guard_step(false, approvals, &composing, &statuses, Some(&subject))
        {
            GuardStep::Settle => {
                self.settling = true;
                let settle = {
                    let _guard = Self::runtime(cx).enter();
                    self.enc.settle(&self.valid_emails())
                };
                let work = Self::runtime(cx).spawn(settle);
                let task = cx.spawn_in(window, async move |this, cx| {
                    let _ = work.await;
                    this.update_in(cx, |this, window, cx| {
                        this.settling = false;
                        this.evaluate(scheduled, window, cx);
                    })
                    .ok();
                });
                self._tasks.push(task);
            }
            GuardStep::Confirm(guards) => {
                self.guards = guards;
                self.guarded = Some(scheduled);
                self.schedule = None;
                cx.notify();
            }
            GuardStep::Send => self.perform(Some(scheduled), window, cx),
        }
    }

    fn evaluate(&mut self, scheduled: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let statuses = self.statuses();
        let composing = self.settings(cx).composing;
        let approvals = self.enc.approvals(&self.valid_emails());
        let subject = self.subject_text(cx);
        match self
            .session
            .guard_step(true, approvals, &composing, &statuses, Some(&subject))
        {
            GuardStep::Confirm(guards) => {
                self.guards = guards;
                self.guarded = Some(scheduled);
                self.schedule = None;
                cx.notify();
            }
            GuardStep::Send | GuardStep::Settle => self.perform(Some(scheduled), window, cx),
        }
    }

    pub(super) fn confirm_guards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.guards.clear();
        if let Some(scheduled) = self.guarded.take() {
            self.perform(Some(scheduled), window, cx);
        }
        cx.notify();
    }

    pub(super) fn cancel_guards(&mut self, cx: &mut Context<Self>) {
        self.guards.clear();
        self.guarded = None;
        cx.notify();
    }

    fn input_now(&self, cx: &App) -> ComposeInput {
        let party = |c: &RecipientChip| Party::new(c.name.clone(), c.email.clone());
        let valid = |list: &[RecipientChip]| list.iter().filter(|c| c.valid).map(party).collect();
        let quote = self.link_quote().map(|q| Quote {
            html: &q.html,
            text: &q.text,
        });
        let body = compose_body(self.editor.read(cx).editor(), quote);
        let ident = self.ident(cx);
        let headers = self.link_ids().map(reply_thread_headers);
        ComposeInput {
            to: valid(&self.to),
            cc: valid(&self.cc),
            bcc: valid(&self.bcc),
            subject: self.subject_text(cx).trim().to_owned(),
            body: body.text,
            body_html: body.html,
            from_email: Some(ident.email.clone()),
            from_name: Some(ident.name.clone()),
            from_alias_id: ident.alias_id.clone(),
            in_reply_to_message_id: headers.as_ref().map(|h| h.in_reply_to_message_id.clone()),
            in_reply_to_header: headers.as_ref().and_then(|h| h.in_reply_to_header.clone()),
            references: headers.map(|h| h.references).unwrap_or_default(),
            ..ComposeInput::default()
        }
    }

    pub(super) fn perform(
        &mut self,
        scheduled: Option<Option<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_send(cx) || !self.body_sendable(cx) {
            self.show_block(cx);
            return;
        }
        self.send_menu = false;
        self.schedule = None;
        self.sending = true;
        self.warn = false;
        let when = self.session.begin(scheduled);
        let input = ComposeInput {
            scheduled_at: when.clone(),
            ..self.input_now(cx)
        };
        let account = SendingAccount {
            account_id: self.account_id.clone(),
            email: self.account_email.clone(),
            full_name: self.full_name.clone(),
        };
        let options = self.session.options();
        let core = core(cx);
        let uploads = self.attachments.read(cx).ready();
        let addresses = self.valid_emails();
        let link = self
            .link_ids()
            .is_none()
            .then(|| self.link_seed().map(str::to_owned))
            .flatten();
        let work = Self::runtime(cx).spawn(async move {
            let mut input = input;
            if let Some(seed) = link {
                match messages::get(core.api(), &account.account_id, &seed).await {
                    Ok(detail) => {
                        let headers = reply_thread_headers(&ReplyThreadIds {
                            seed_id: seed,
                            external_message_id: detail.external_message_id,
                            references: detail.references,
                        });
                        input.in_reply_to_message_id = Some(headers.in_reply_to_message_id);
                        input.in_reply_to_header = headers.in_reply_to_header;
                        input.references = headers.references;
                    }
                    Err(_) => {
                        return (
                            Err(SendError::Unknown {
                                message: Some(m::mail_compose_link_failed().to_owned()),
                            }),
                            Vec::new(),
                        );
                    }
                }
            }
            let (ids, mut items): (Vec<String>, Vec<upload::Uploaded>) =
                uploads.into_iter().unzip();
            if let Err(err) = upload::ensure_recipient_copies(
                &core,
                &account.account_id,
                &mut items,
                &addresses,
                &options.accepted_keys,
                &CancellationToken::new(),
            )
            .await
            {
                return (Err(err), Vec::new());
            }
            let input = ComposeInput {
                attachments: upload::compose_attachments(&items),
                ..input
            };
            let result = dispatch_send(&core, &account, &input, &options).await;
            let copies = ids
                .into_iter()
                .zip(items.into_iter().map(|u| u.copies))
                .collect::<Vec<_>>();
            (result, copies)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let (result, copies) = match work.await {
                Ok(done) => done,
                Err(_) => (
                    Err(SendError::Unknown {
                        message: Some(m::mail_compose_send_failed().to_owned()),
                    }),
                    Vec::new(),
                ),
            };
            this.update_in(cx, |this, _, cx| {
                this.attachments.update(cx, |a, _| a.store_copies(copies));
                this.finished(result, when, cx)
            })
            .ok();
        });
        self._tasks.push(task);
        cx.notify();
    }

    fn finished(
        &mut self,
        result: Result<thelemail_core::send::Sent, SendError>,
        when: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.sending = false;
        match self.session.finish(result) {
            Ok(_) => {
                self.forget_draft(cx);
                self.last_key = self.key(cx);
                let archive = self.reply.as_ref().is_some_and(|r| r.archive_after);
                cx.emit(ComposeEvent::Sent {
                    scheduled_at: when,
                    archive,
                });
            }
            Err(_) => {
                if self.session.wants_recheck() {
                    let emails = self.valid_emails();
                    let _guard = Self::runtime(cx).enter();
                    self.enc.recheck(&emails);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn retry_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.perform(None, window, cx);
    }

    pub(super) fn trust_and_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(SendError::Tofu(block)) = self.session.error().cloned()
            && let RecipientBlock::KeyChange(change) = *block
        {
            self.session.trust_key_change(&change);
        }
        self.perform(None, window, cx);
    }

    pub(super) fn accept_external_and_send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SendError::ExternalKeyChange(block)) = self.session.error().cloned() else {
            self.perform(None, window, cx);
            return;
        };
        let RecipientBlock::ExternalKeyChange(block) = *block else {
            self.perform(None, window, cx);
            return;
        };
        let core = core(cx);
        let account = self.account_id.clone();
        let mut session = std::mem::take(&mut self.session);
        let work = Self::runtime(cx).spawn(async move {
            let ok = session
                .accept_external_key(&core, &account, &block)
                .await
                .is_ok();
            (session, ok)
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok((session, ok)) = work.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.session = session;
                if ok {
                    this.perform(None, window, cx);
                } else {
                    cx.notify();
                }
            })
            .ok();
        });
        self._tasks.push(task);
    }

    pub(super) fn clear_error(&mut self, cx: &mut Context<Self>) {
        self.session.clear();
        cx.notify();
    }

    pub(super) fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.session.dismiss();
        cx.notify();
    }

    pub(super) fn open_schedule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.send_menu = false;
        if !self.can_send(cx) {
            self.show_block(cx);
            return;
        }
        let picker =
            cx.new(|cx| super::schedule::SchedulePicker::new(&self.account_id, window, cx));
        self._subscriptions.push(cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &super::schedule::ScheduleEvent, window, cx| match event {
                super::schedule::ScheduleEvent::Schedule(when) => {
                    this.schedule = None;
                    this.run_send(Some(when.clone()), window, cx);
                }
                super::schedule::ScheduleEvent::Close => {
                    this.schedule = None;
                    cx.notify();
                }
            },
        ));
        self.schedule = Some(picker);
        cx.notify();
    }

    pub(super) fn add_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = paths.paths().to_vec();
        self.attachments.update(cx, |a, cx| a.add_paths(paths, cx));
    }

    pub(super) fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(m::mail_compose_attach().into()),
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await {
                this.update(cx, |this, cx| {
                    this.attachments.update(cx, |a, cx| a.add_paths(paths, cx));
                })
                .ok();
            }
        });
        self._tasks.push(task);
    }

    fn reattach_inline(&mut self, cids: &[String], cx: &mut Context<Self>) {
        if self.bundle_locked {
            return;
        }
        for cid in cids {
            if self.attachments.read(cx).has_inline(cid) {
                continue;
            }
            let image = self
                .editor_images
                .lock()
                .ok()
                .and_then(|images| images.get(&format!("cid:{cid}")).cloned());
            let attached = image.is_some_and(|image| {
                self.attachments
                    .update(cx, |a, cx| a.attach_inline(&image, cid.clone(), cx))
            });
            if !attached {
                self.editor.update(cx, |editor, cx| {
                    editor.edit(cx, |e| {
                        e.remove_inline_image(cid);
                    })
                });
            }
        }
    }

    fn paste_image(&mut self, image: &Arc<Image>, cx: &mut Context<Self>) {
        let Some(cid) = self.attachments.update(cx, |a, cx| a.add_image(image, cx)) else {
            return;
        };
        if let Ok(mut images) = self.editor_images.lock() {
            images.insert(format!("cid:{cid}"), image.clone());
        }
        self.editor.update(cx, |editor, cx| {
            editor.edit(cx, |e| e.insert_image(thelemail_editor::Image::inline(cid)))
        });
    }

    pub(super) fn doc(&self, cx: &App) -> DraftDoc {
        let from = match self.revoked(cx) {
            Some((email, name)) => DraftFrom { email, name },
            None => {
                let ident = self.ident(cx);
                DraftFrom {
                    email: ident.email,
                    name: ident.name,
                }
            }
        };
        let editor = self.editor.read(cx).editor();
        let headers = self.link_ids().map(reply_thread_headers);
        let seed = self.link_seed().map(str::to_owned);
        DraftDoc {
            v: DRAFT_DOC_VERSION,
            from,
            to: recipients(&self.to),
            cc: recipients(&self.cc),
            bcc: recipients(&self.bcc),
            subject: self.subject_text(cx),
            body_html: editor.html(),
            body_text: editor.text(),
            in_reply_to_message_id: seed.map(|seed| {
                headers
                    .as_ref()
                    .map_or(seed, |h| h.in_reply_to_message_id.clone())
            }),
            in_reply_to_header: headers.as_ref().and_then(|h| h.in_reply_to_header.clone()),
            references: headers.map(|h| h.references).filter(|r| !r.is_empty()),
            reply: self.link_ref(),
            attachments: Vec::new(),
        }
    }

    fn key(&self, cx: &App) -> String {
        self.key_with(&self.attachments.read(cx).sig(), cx)
    }

    fn key_with(&self, sig: &str, cx: &App) -> String {
        format!(
            "{}|{}",
            serde_json::to_string(&self.doc(cx)).unwrap_or_default(),
            sig
        )
    }

    fn ensure_id(&mut self, cx: &App) -> String {
        if let Some(id) = &self.draft_id {
            return id.clone();
        }
        let id = new_draft_id();
        core(cx).drafts().claim(&self.account_id, &id);
        self.draft_id = Some(id.clone());
        id
    }

    fn bundle_changed(&self, cx: &App) -> bool {
        !self.bundle_locked && self.attachments.read(cx).sig() != self.bundle_sig
    }

    fn bundle_plan(&self, cx: &App) -> (Bundle, String) {
        let attachments = self.attachments.read(cx);
        let sig = attachments.sig();
        if !self.bundle_changed(cx) {
            return (Bundle::Keep(self.bundle_metas.clone()), sig);
        }
        if attachments.is_empty() {
            return (Bundle::Clear, sig);
        }
        match attachments.sources() {
            Some(sources) => (Bundle::Replace(sources), sig),
            None => (
                Bundle::Keep(self.bundle_metas.clone()),
                self.bundle_sig.clone(),
            ),
        }
    }

    fn local_copy(&mut self, cx: &App) -> Option<Local> {
        if self.draft_id.is_none() && self.attachments.read(cx).is_empty() && !self.worth(cx) {
            return None;
        }
        let draft_id = self.ensure_id(cx);
        let changed = self.bundle_changed(cx);
        let mut doc = self.doc(cx);
        doc.attachments = self.bundle_metas.clone();
        Some(Local {
            draft_id,
            doc,
            files: if changed {
                self.attachments.read(cx).files()
            } else {
                None
            },
            changed,
            revision: pending::revision(),
        })
    }

    fn write_local(&mut self, cx: &mut Context<Self>) {
        if self.load != DraftLoad::Ready || self.sending || self.key(cx) == self.last_key {
            return;
        }
        let Some(local) = self.local_copy(cx) else {
            return;
        };
        let core = core(cx);
        let account = self.account_id.clone();
        let writes = self.writes.clone();
        Self::runtime(cx).spawn(async move {
            let _turn = writes.lock().await;
            let _ =
                tokio::task::spawn_blocking(move || pending::keep(&core, &account, &local)).await;
        });
    }

    fn forget_draft(&mut self, cx: &mut Context<Self>) {
        self.stop_saving();
        let Some(id) = self.draft_id.take() else {
            return;
        };
        let core = core(cx);
        let account = self.account_id.clone();
        let writes = self.writes.clone();
        Self::runtime(cx).spawn(async move {
            let _turn = writes.lock().await;
            if let Err(err) = draft::delete(&core, &account, &id).await {
                tracing::warn!("compose: draft not deleted: {err}");
            }
            core.drafts().release(&account, &id);
        });
    }

    pub(super) fn drop_draft(&mut self, cx: &mut Context<Self>) {
        self.stop_saving();
        if let Some(id) = self.draft_id.take() {
            core(cx).drafts().release(&self.account_id, &id);
        }
        self.attachments.update(cx, |a, _| a.cancel_all());
        self.last_key = self.key(cx);
        cx.emit(ComposeEvent::Close);
    }

    fn worth(&self, cx: &App) -> bool {
        if self.reply.is_some() {
            return !self.editor.read(cx).editor().text().trim().is_empty()
                || !self.attachments.read(cx).is_empty();
        }
        is_worth_saving(&self.doc(cx), self.forward.is_some())
    }

    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.key(cx) != self.last_key
            && (self.draft_id.is_some() || !self.attachments.read(cx).is_empty() || self.worth(cx))
    }

    pub(super) fn facts(&self, cx: &App) -> DraftSaveFacts {
        DraftSaveFacts {
            load: self.load,
            saving: self.saving,
            failed: self.failed,
            dirty: self.dirty(cx),
            persisted: self.draft_id.is_some() && !self.last_key.is_empty(),
        }
    }

    pub(super) fn save_status(&self, cx: &App) -> DraftSaveStatus {
        draft_save_status(self.facts(cx))
    }

    pub(super) fn save_failed(&self) -> bool {
        self.load == DraftLoad::Ready && self.failed
    }

    pub(super) fn may_close(&self, cx: &App) -> bool {
        may_close(self.facts(cx))
    }

    fn closing(&self, cx: &App) -> Closing {
        let kept = self.kept_key.as_ref() == Some(&self.key(cx));
        closing(self.facts(cx), kept)
    }

    fn holds(&self, cx: &App) -> bool {
        self.sending
            || self.uploading(cx)
            || (self.load == DraftLoad::Ready && (self.dirty(cx) || self.saving || self.failed))
    }

    fn resolve_waiters(&mut self) {
        for waiter in self.waiters.drain(..) {
            let _ = waiter.send(());
        }
    }

    fn settle_local(&self, cx: &App) {
        let Some(id) = self.draft_id.clone() else {
            return;
        };
        let core = core(cx);
        let account = self.account_id.clone();
        let writes = self.writes.clone();
        let revision = pending::revision();
        Self::runtime(cx).spawn(async move {
            let _turn = writes.lock().await;
            let _ = tokio::task::spawn_blocking(move || {
                pending::settle(&core, &account, &id, revision)
            })
            .await;
        });
    }

    pub(super) fn persist(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            self.again = true;
            return;
        }
        if self.load != DraftLoad::Ready || self.sending {
            self.resolve_waiters();
            return;
        }
        if self.key(cx) == self.last_key {
            self.settle_local(cx);
            self.resolve_waiters();
            return;
        }
        let Some(local) = self.local_copy(cx) else {
            self.resolve_waiters();
            return;
        };
        self.autosave = None;
        let (bundle, sig) = self.bundle_plan(cx);
        let key = self.key_with(&sig, cx);
        self.saving = true;
        cx.notify();
        let core = core(cx);
        let account = self.account_id.clone();
        let writes = self.writes.clone();
        let work = Self::runtime(cx).spawn(async move {
            let _turn = writes.lock().await;
            let keeping = local.clone();
            let worker = core.clone();
            let owner = account.clone();
            let whole = !local.changed || local.files.is_some();
            let kept = matches!(
                tokio::task::spawn_blocking(move || pending::keep(&worker, &owner, &keeping)).await,
                Ok(Ok(true))
            );
            let result = pending::persist(&core, &account, &local, &bundle).await;
            let mut doc = local.doc.clone();
            if let Ok(saved) = &result {
                doc.attachments = saved.metas.clone();
            }
            drafts_core::upsert_local(
                &core,
                &account,
                drafts_core::row_from_doc(&local.draft_id, &doc, result.is_err()),
            );
            (result, whole && kept)
        });
        let task = cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.saving = false;
                if matches!(result, Ok((_, true))) {
                    this.kept_key = Some(key.clone());
                }
                match result.map(|(saved, _)| saved) {
                    Ok(Ok(saved)) => {
                        this.failed = false;
                        this.last_key = key;
                        this.bundle_sig = sig;
                        this.bundle_metas = saved.metas;
                    }
                    Ok(Err(err)) => {
                        tracing::warn!("compose: draft not saved: {err}");
                        this.failed = true;
                    }
                    Err(_) => this.failed = true,
                }
                if std::mem::take(&mut this.again) {
                    this.persist(cx);
                } else {
                    this.resolve_waiters();
                }
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }

    pub(super) fn settle(&mut self, cx: &mut Context<Self>) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        self.waiters.push(tx);
        self.persist(cx);
        rx
    }

    pub(super) fn retry_save(&mut self, cx: &mut Context<Self>) {
        self.failed = false;
        self.persist(cx);
    }

    pub fn close_keeping_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if self.load != DraftLoad::Ready {
            cx.emit(ComposeEvent::Close);
            return;
        }
        self.closing = true;
        cx.notify();
        let rx = self.settle(cx);
        let task = cx.spawn_in(window, async move |this, cx| {
            let _ = rx.await;
            this.update(cx, |this, cx| {
                this.closing = false;
                match this.closing(cx) {
                    Closing::Close => cx.emit(ComposeEvent::Close),
                    Closing::Ask => {
                        this.confirm_discard = true;
                        cx.emit(ComposeEvent::Focus);
                    }
                    Closing::Stay => {}
                }
                cx.notify();
            })
            .ok();
        });
        self._tasks.push(task);
    }

    pub(super) fn ask_discard(&mut self, cx: &mut Context<Self>) {
        if self.draft_id.is_some() || !self.attachments.read(cx).is_empty() || self.worth(cx) {
            self.confirm_discard = true;
            cx.notify();
        } else {
            self.discard(cx);
        }
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) {
        self.confirm_discard = false;
        self.attachments.update(cx, |a, _| a.cancel_all());
        self.forget_draft(cx);
        self.last_key = self.key(cx);
        cx.emit(ComposeEvent::Close);
    }

    fn flush_on_release(&mut self, cx: &mut App) {
        self.attachments.update(cx, |a, _| a.cancel_all());
        let core = core(cx);
        let releasing = self.draft_id.clone();
        let dirty = self.load == DraftLoad::Ready
            && !self.sending
            && !self.saving
            && self.key(cx) != self.last_key;
        let local = if dirty { self.local_copy(cx) } else { None };
        let account = self.account_id.clone();
        let Some(local) = local else {
            if let Some(id) = releasing {
                core.drafts().release(&account, &id);
            }
            return;
        };
        let (bundle, _) = self.bundle_plan(cx);
        let writes = self.writes.clone();
        Self::runtime(cx).spawn(async move {
            let _turn = writes.lock().await;
            let keeping = local.clone();
            let worker = core.clone();
            let owner = account.clone();
            let _ =
                tokio::task::spawn_blocking(move || pending::keep(&worker, &owner, &keeping)).await;
            let result = pending::persist(&core, &account, &local, &bundle).await;
            if let Err(err) = &result {
                tracing::warn!("compose: draft not saved on close: {err}");
            }
            let mut doc = local.doc.clone();
            if let Ok(saved) = &result {
                doc.attachments = saved.metas.clone();
            }
            drafts_core::upsert_local(
                &core,
                &account,
                drafts_core::row_from_doc(&local.draft_id, &doc, result.is_err()),
            );
            core.drafts().release(&account, &local.draft_id);
        });
    }
}
