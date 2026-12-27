use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use thelemail_ui::face::{Face, FaceHoverExt as _};
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, EventEmitter, FocusHandle, Image, ImageFormat,
    ImageSource, InteractiveElement, IntoElement, ObjectFit, ParentElement, Render, SharedString,
    Styled, StyledImage as _, Task, WeakEntity, Window, div, img,
};
use thelemail_core::Core;
use thelemail_core::attachments::kind;
use thelemail_core::compose::attachments::{
    self as files, AdmitError, MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS, MAX_TOTAL_BYTES, admit,
    content_type_for, pasted_image,
};
use thelemail_core::compose::upload::{
    self, Copies, Failure, Outcome, Policy, Source, Update, Uploaded,
};
use thelemail_core::drafts::pending::LocalFile;
use thelemail_core::send::block::{AttachmentStatus, TrackedAttachment};
use thelemail_i18n::m;
use thelemail_mime::Disposition;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::progress::ProgressBar;
use thelemail_ui::theme::{ActiveTokens as _, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL_COMPACT};
use tokio_util::sync::CancellationToken;

use crate::mail::reader::attachments::{kind_icon, size_text};
use crate::services::Services;

const CARD_MIN_W: f32 = 260.0;
const THUMB: f32 = 32.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentsEvent {
    Changed,
    InlineRemoved(String),
}

enum Msg {
    Read(Source),
    Unreadable,
    Update(Update),
    Done(Outcome),
}

pub struct Item {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub content_id: Option<String>,
    pub status: AttachmentStatus,
    pub progress: f32,
    pub failure: Option<Failure>,
    pub retrying: bool,
    preview: Option<Arc<Image>>,
    path: Option<PathBuf>,
    source: Option<Source>,
    copies: Copies,
    cancel: CancellationToken,
    retry_focus: FocusHandle,
}

impl Item {
    fn failed(&self) -> bool {
        matches!(
            self.status,
            AttachmentStatus::Error | AttachmentStatus::Cancelled
        )
    }

    fn working(&self) -> bool {
        matches!(
            self.status,
            AttachmentStatus::Queued | AttachmentStatus::Encrypting | AttachmentStatus::Uploading
        )
    }

    fn shown(&self) -> bool {
        self.content_id.is_none() || self.status != AttachmentStatus::Ready
    }

    fn state_label(&self) -> &'static str {
        if self.status == AttachmentStatus::Ready {
            m::mail_attach_ready()
        } else if self.retrying {
            m::mail_attach_retrying()
        } else if self.status == AttachmentStatus::Error && self.failure == Some(Failure::Refused) {
            m::mail_attach_err_refused()
        } else if self.failed() {
            m::mail_attach_upload_failed()
        } else if self.status == AttachmentStatus::Encrypting {
            m::mail_attach_encrypting()
        } else {
            m::mail_attach_uploading()
        }
    }
}

fn gpui_format(content_type: &str) -> Option<ImageFormat> {
    match content_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        "image/bmp" => Some(ImageFormat::Bmp),
        "image/tiff" => Some(ImageFormat::Tiff),
        _ => None,
    }
}

pub fn new_content_id() -> String {
    format!("img-{}{}", uuid_hex(), thelemail_editor::INLINE_CID_DOMAIN)
}

fn uuid_hex() -> String {
    thelemail_core::drafts::doc::new_draft_id().replace('-', "")
}

pub struct Attachments {
    account_id: String,
    items: Vec<Item>,
    error: Option<String>,
    recipients: Vec<String>,
    tasks: HashMap<String, Task<()>>,
}

impl EventEmitter<AttachmentsEvent> for Attachments {}

impl Attachments {
    pub fn new(account_id: String) -> Self {
        Self {
            account_id,
            items: Vec::new(),
            error: None,
            recipients: Vec::new(),
            tasks: HashMap::new(),
        }
    }

    fn core(cx: &App) -> Arc<Core> {
        cx.global::<Services>().core().clone()
    }

    fn runtime(cx: &App) -> tokio::runtime::Handle {
        cx.global::<Services>().runtime().clone()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn sig(&self) -> String {
        self.items
            .iter()
            .map(|i| {
                format!(
                    "{}:{}:{}",
                    i.id,
                    if i.content_id.is_some() {
                        "inline"
                    } else {
                        "attachment"
                    },
                    i.content_id.as_deref().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    pub fn sources(&self) -> Option<Vec<Source>> {
        self.items.iter().map(|i| i.source.clone()).collect()
    }

    pub fn files(&self) -> Option<Vec<LocalFile>> {
        self.items
            .iter()
            .map(|i| {
                Some(LocalFile {
                    path: i.path.clone()?,
                    name: i.name.clone(),
                })
            })
            .collect()
    }

    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        cx.notify();
    }

    pub fn restore(&mut self, sources: Vec<Source>, cx: &mut Context<Self>) {
        let mut started = Vec::new();
        for source in sources {
            let mut item = self.item(source.filename.clone(), source.bytes.len() as u64, cx);
            item.content_id = source.content_id.clone();
            if let Some(format) = gpui_format(&source.content_type) {
                item.preview = Some(Arc::new(Image::from_bytes(
                    format,
                    source.bytes.as_ref().clone(),
                )));
            }
            item.source = Some(source);
            started.push(item.id.clone());
            self.items.push(item);
        }
        for id in started {
            self.start(&id, cx);
        }
        cx.notify();
    }

    pub fn restore_paths(
        &mut self,
        files: Vec<LocalFile>,
        sources: Vec<Source>,
        cx: &mut Context<Self>,
    ) {
        let before = self.items.len();
        self.restore(sources, cx);
        for (item, file) in self.items[before..].iter_mut().zip(files) {
            item.path = Some(file.path);
        }
    }

    pub fn visible(&self) -> bool {
        self.error.is_some() || self.items.iter().any(Item::shown)
    }

    pub fn uploading(&self) -> bool {
        self.items.iter().any(Item::working)
    }

    pub fn set_recipients(&mut self, recipients: Vec<String>) {
        self.recipients = recipients;
    }

    pub fn tracked(&self) -> Vec<TrackedAttachment> {
        self.items
            .iter()
            .map(|i| TrackedAttachment {
                id: i.id.clone(),
                name: i.name.clone(),
                status: i.status,
            })
            .collect()
    }

    pub fn ready(&self) -> Vec<(String, Uploaded)> {
        self.items
            .iter()
            .filter(|i| i.status == AttachmentStatus::Ready)
            .filter_map(|i| {
                Some((
                    i.id.clone(),
                    Uploaded {
                        source: i.source.clone()?,
                        copies: i.copies.clone(),
                    },
                ))
            })
            .collect()
    }

    pub fn store_copies(&mut self, copies: Vec<(String, Copies)>) {
        for (id, copies) in copies {
            if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
                item.copies = copies;
            }
        }
    }

    pub fn retry_focus(&self, id: &str) -> Option<FocusHandle> {
        self.items
            .iter()
            .find(|i| i.id == id)
            .map(|i| i.retry_focus.clone())
    }

    fn admit_error(err: AdmitError) -> String {
        match err {
            AdmitError::TooMany => m::mail_compose_att_max_count(MAX_ATTACHMENTS as u64),
            AdmitError::TooLarge { name } => {
                m::mail_compose_att_too_large(name, size_text(MAX_ATTACHMENT_BYTES))
            }
            AdmitError::TotalTooLarge => {
                m::mail_compose_att_total_too_large(size_text(MAX_TOTAL_BYTES))
            }
        }
    }

    fn sizes(&self) -> Vec<u64> {
        self.items.iter().map(|i| i.size).collect()
    }

    fn item(&self, name: String, size: u64, cx: &mut Context<Self>) -> Item {
        Item {
            id: thelemail_core::drafts::doc::new_draft_id(),
            name,
            size,
            content_id: None,
            status: AttachmentStatus::Queued,
            progress: 0.0,
            failure: None,
            retrying: false,
            preview: None,
            path: None,
            source: None,
            copies: Copies::default(),
            cancel: CancellationToken::new(),
            retry_focus: cx.focus_handle(),
        }
    }

    pub fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        self.error = None;
        cx.notify();
        let stat = Self::runtime(cx).spawn_blocking(move || files::stat(&paths));
        let task = cx.spawn(async move |this, cx| {
            let Ok(stat) = stat.await else {
                return;
            };
            this.update(cx, |this, cx| this.admit_paths(stat, cx)).ok();
        });
        task.detach();
    }

    fn admit_paths(&mut self, stat: files::Stat, cx: &mut Context<Self>) {
        let named: Vec<(String, u64)> = stat
            .picked
            .iter()
            .map(|p| (p.name.clone(), p.size))
            .collect();
        let admitted = admit(&self.sizes(), &named);
        let mut started = Vec::new();
        for i in admitted.accepted {
            let picked = stat.picked[i].clone();
            let mut item = self.item(picked.name, picked.size, cx);
            item.path = Some(picked.path);
            started.push(item.id.clone());
            self.items.push(item);
        }
        self.error = match (admitted.error, stat.unreadable.first()) {
            (Some(err), _) => Some(Self::admit_error(err)),
            (None, Some(name)) => Some(m::desktop_compose_att_unreadable(name.clone())),
            (None, None) => None,
        };
        for id in started {
            self.start(&id, cx);
        }
        cx.emit(AttachmentsEvent::Changed);
        cx.notify();
    }

    pub fn add_image(&mut self, image: &Image, cx: &mut Context<Self>) -> Option<String> {
        let content_id = new_content_id();
        self.attach_inline(image, content_id.clone(), cx)
            .then_some(content_id)
    }

    pub fn has_inline(&self, content_id: &str) -> bool {
        self.items
            .iter()
            .any(|i| i.content_id.as_deref() == Some(content_id))
    }

    pub fn attach_inline(
        &mut self,
        image: &Image,
        content_id: String,
        cx: &mut Context<Self>,
    ) -> bool {
        self.error = None;
        let content_type = image.format.mime_type();
        let size = image.bytes.len() as u64;
        let admitted = admit(
            &self.sizes(),
            &[(m::desktop_compose_pasted_image().to_owned(), size)],
        );
        if let Some(err) = admitted.error {
            self.error = Some(Self::admit_error(err));
            cx.notify();
            return false;
        }
        let mut item = self.item(m::desktop_compose_pasted_image().to_owned(), size, cx);
        item.content_id = Some(content_id.clone());
        item.preview = Some(Arc::new(Image::from_bytes(
            image.format,
            image.bytes.clone(),
        )));
        item.source = Some(Source {
            filename: String::new(),
            content_type: content_type.to_owned(),
            disposition: Disposition::Inline,
            content_id: Some(content_id),
            bytes: Arc::new(image.bytes.clone()),
        });
        let id = item.id.clone();
        self.items.push(item);
        self.start(&id, cx);
        cx.emit(AttachmentsEvent::Changed);
        cx.notify();
        true
    }

    pub fn retry(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return;
        };
        if !item.failed() || item.failure == Some(Failure::Refused) {
            return;
        }
        item.cancel = CancellationToken::new();
        item.status = AttachmentStatus::Queued;
        item.progress = 0.0;
        item.failure = None;
        item.retrying = false;
        self.start(id, cx);
        cx.emit(AttachmentsEvent::Changed);
        cx.notify();
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(at) = self.items.iter().position(|i| i.id == id) else {
            return;
        };
        let item = self.items.remove(at);
        item.cancel.cancel();
        self.tasks.remove(id);
        if self.items.is_empty() {
            self.error = None;
        }
        if let Some(cid) = item.content_id {
            cx.emit(AttachmentsEvent::InlineRemoved(cid));
        }
        cx.emit(AttachmentsEvent::Changed);
        cx.notify();
    }

    pub fn keep_inline(&mut self, content_ids: &[String], cx: &mut Context<Self>) {
        let gone: Vec<String> = self
            .items
            .iter()
            .filter(|i| {
                i.content_id
                    .as_ref()
                    .is_some_and(|cid| !content_ids.contains(cid))
            })
            .map(|i| i.id.clone())
            .collect();
        if gone.is_empty() {
            return;
        }
        for id in &gone {
            if let Some(at) = self.items.iter().position(|i| &i.id == id) {
                self.items.remove(at).cancel.cancel();
                self.tasks.remove(id);
            }
        }
        cx.emit(AttachmentsEvent::Changed);
        cx.notify();
    }

    pub fn cancel_all(&mut self) {
        for item in &self.items {
            item.cancel.cancel();
        }
        self.tasks.clear();
    }

    fn start(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(ordinal) = self.items.iter().position(|i| i.id == id) else {
            return;
        };
        let item = &self.items[ordinal];
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let recipients = self.recipients.clone();
        let cancel = item.cancel.clone();
        let source = item.source.clone();
        let path = item.path.clone();
        let name = item.name.clone();
        let (tx, rx) = async_channel::unbounded::<Msg>();
        Self::runtime(cx).spawn(async move {
            let source = match source {
                Some(source) => prepare(source).await,
                None => read(path, name).await,
            };
            let Some(source) = source else {
                let _ = tx.send(Msg::Unreadable).await;
                return;
            };
            let _ = tx.send(Msg::Read(source.clone())).await;
            let sink = tx.clone();
            let report = move |u: Update| {
                let _ = sink.try_send(Msg::Update(u));
            };
            let outcome = upload::upload(
                &core,
                &account,
                &source,
                &recipients,
                ordinal as u32,
                Policy::default(),
                &cancel,
                &report,
            )
            .await;
            let _ = tx.send(Msg::Done(outcome)).await;
        });
        let key = id.to_owned();
        let task = cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let applied = this.update(cx, |this, cx| this.apply(&key, msg, cx));
                if applied.is_err() {
                    break;
                }
            }
        });
        self.tasks.insert(id.to_owned(), task);
    }

    fn apply(&mut self, id: &str, msg: Msg, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else {
            return;
        };
        let before = item.status;
        match msg {
            Msg::Read(source) => {
                if item.preview.is_none()
                    && let Some(format) = gpui_format(&source.content_type)
                {
                    item.preview = Some(Arc::new(Image::from_bytes(
                        format,
                        source.bytes.as_ref().clone(),
                    )));
                }
                item.source = Some(source);
                cx.emit(AttachmentsEvent::Changed);
            }
            Msg::Unreadable => {
                item.status = AttachmentStatus::Error;
                item.failure = Some(Failure::Refused);
                self.error = Some(m::desktop_compose_att_unreadable(item.name.clone()));
            }
            Msg::Update(Update::Encrypting) => {
                item.status = AttachmentStatus::Encrypting;
                item.progress = 0.0;
            }
            Msg::Update(Update::Uploading) => item.status = AttachmentStatus::Uploading,
            Msg::Update(Update::Progress(p)) => item.progress = p,
            Msg::Update(Update::Retrying) => item.retrying = true,
            Msg::Done(outcome) => {
                item.retrying = false;
                match outcome {
                    Outcome::Ready(copies) => {
                        item.copies = copies;
                        item.progress = 1.0;
                        item.status = AttachmentStatus::Ready;
                    }
                    Outcome::Failed(failure) => {
                        item.status = AttachmentStatus::Error;
                        item.failure = Some(failure);
                    }
                    Outcome::Cancelled => item.status = AttachmentStatus::Cancelled,
                }
            }
        }
        if item.status != before {
            cx.emit(AttachmentsEvent::Changed);
        }
        cx.notify();
    }
}

async fn read(path: Option<PathBuf>, name: String) -> Option<Source> {
    let path = path?;
    let bytes = tokio::task::spawn_blocking(move || files::read(&path))
        .await
        .ok()?
        .ok()?;
    Some(Source {
        content_type: content_type_for(&name).to_owned(),
        filename: name,
        disposition: Disposition::Attachment,
        content_id: None,
        bytes: Arc::new(bytes),
    })
}

async fn prepare(source: Source) -> Option<Source> {
    if source.disposition != Disposition::Inline || !source.filename.is_empty() {
        return Some(source);
    }
    tokio::task::spawn_blocking(move || {
        let image = pasted_image(&source.content_type, source.bytes.as_ref().clone())?;
        Some(Source {
            filename: format!("image.{}", image.extension),
            content_type: image.content_type.to_owned(),
            bytes: Arc::new(image.bytes),
            ..source
        })
    })
    .await
    .ok()
    .flatten()
}

fn eid(name: &'static str, key: &str) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(key.to_owned()),
    )
}

fn sans(size: f32) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn figures(size: f32) -> gpui_kit::Div {
    div().figures(size)
}

fn card(item: &Item, this: &WeakEntity<Attachments>, theme: Theme) -> AnyElement {
    let this = this.clone();
    let c = |t| theme.color(t);
    let key = item.id.clone();
    let failed = item.failed();
    let file_kind = kind::file_kind(&item.name);
    let thumb = match &item.preview {
        Some(image) => div().size(px(THUMB)).child(
            img(ImageSource::Image(image.clone()))
                .size(px(THUMB))
                .rounded(px(RADIUS_CONTROL_COMPACT))
                .object_fit(ObjectFit::Cover),
        ),
        None => div()
            .size(px(THUMB))
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::hidden(kind_icon(file_kind))
                    .size(20.0)
                    .color(c(ColorToken::FgMuted)),
            ),
    };
    let state_color = if item.retrying {
        c(ColorToken::Warning700)
    } else if failed {
        c(ColorToken::Danger700)
    } else {
        c(ColorToken::FgMuted)
    };
    let info = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .flex_1()
        .min_w_0()
        .child(
            sans(13.5)
                .font_weight(gpui_kit::FontWeight(550.0))
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(c(ColorToken::FgStrong))
                .child(item.name.clone()),
        )
        .child(
            div()
                .flex()
                .child(
                    figures(12.0)
                        .text_color(c(ColorToken::FgMuted))
                        .child(size_text(item.size)),
                )
                .child(
                    sans(12.0)
                        .text_color(state_color)
                        .child(format!(" · {}", item.state_label())),
                ),
        );
    let actions = if failed {
        let retry = (item.failure != Some(Failure::Refused)).then(|| {
            let (this, id) = (this.clone(), key.clone());
            Button::new(eid("compose-att-retry", &key))
                .variant(Variant::Neutral)
                .size(Size::Sm)
                .label(m::common_retry())
                .track_focus(&item.retry_focus)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |a, cx| a.retry(&id, cx)).ok();
                })
        });
        let (this, id) = (this.clone(), key.clone());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .children(retry)
            .child(
                Button::new(eid("compose-att-remove", &key))
                    .ghost()
                    .size(Size::Sm)
                    .label(m::common_remove())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |a, cx| a.remove(&id, cx)).ok();
                    }),
            )
    } else {
        let id = key.clone();
        div().flex_none().child(
            Button::new(eid("compose-att-x", &key))
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::Close)
                .tooltip(m::common_remove())
                .accessibility_label(m::common_remove())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |a, cx| a.remove(&id, cx)).ok();
                }),
        )
    };
    let border = if failed {
        c(ColorToken::Danger500).blend(c(ColorToken::Border).opacity(0.45))
    } else {
        c(ColorToken::Border)
    };
    div()
        .id(eid("compose-att", &key))
        .relative()
        .flex()
        .items_center()
        .gap(px(12.0))
        .min_w(px(CARD_MIN_W))
        .max_w_full()
        .px(px(12.0))
        .py(px(9.0))
        .face_hover(
            Face::new(gpui_kit::transparent_black()).edge(border),
            gpui_kit::transparent_black(),
            c(ColorToken::BorderStrong),
        )
        .child(div().flex_none().child(thumb))
        .child(info)
        .child(actions)
        .when(item.working(), |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(12.0))
                    .right(px(12.0))
                    .bottom(px(4.0))
                    .child(
                        ProgressBar::new(eid("compose-att-bar", &key), item.progress)
                            .label(item.name.clone())
                            .theme(theme),
                    ),
            )
        })
        .into_any_element()
}

impl Render for Attachments {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.entity().downgrade();
        let shown: Vec<AnyElement> = self
            .items
            .iter()
            .filter(|i| i.shown())
            .map(|i| card(i, &this, theme))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when(!shown.is_empty(), |el| {
                el.child(div().flex().flex_wrap().gap(px(10.0)).children(shown))
            })
            .when_some(self.error.clone(), |el, err| {
                el.child(
                    sans(12.5)
                        .text_color(theme.color(ColorToken::Danger700))
                        .child(err),
                )
            })
    }
}
