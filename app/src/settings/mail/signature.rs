use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Image, ImageFormat, ImageSource,
    IntoElement, ParentElement, PathPromptOptions, Render, SharedString, Styled, Subscription,
    Task, Text, Window, div,
};
use thelemail_core::account::profile_draft::{ProfileDraft, SignatureAddress};
use thelemail_core::compose::identities::AccountAddress;
use thelemail_core::compose::signature::{OpenedImage, SignatureMode};
use thelemail_core::compose::signature_edit::{
    self, ACCEPTED_IMAGE_TYPES, EditError, MAX_IMAGE_BYTES, SignatureDraft, Target,
};
use thelemail_editor::source::{SourceKind, detect_source_kind, html_to_markdown, render_source};
use thelemail_i18n::m;
use thelemail_render::{has_renderable_html, sanitize_signature_html};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::editor::{EditorEvent, EditorToolbar, Pasted, RichEditor};
use thelemail_ui::feedback::Link;
use thelemail_ui::field::TextArea;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{LinkDialog, LinkDialogEvent};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::services::Services;
use crate::settings::task;

const EDITOR_HEIGHT: f32 = 150.0;
const PREVIEW_HEIGHT: f32 = 110.0;
const UNDO_WINDOW: Duration = Duration::from_secs(8);
const NOTE_HEIGHT: f32 = 20.0;

type Images = Arc<Mutex<HashMap<String, Arc<Image>>>>;

fn format_of(content_type: &str) -> Option<ImageFormat> {
    match content_type {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" | "image/jpg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        "image/webp" => Some(ImageFormat::Webp),
        _ => None,
    }
}

fn content_type_of(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::Webp => Some("image/webp"),
        _ => None,
    }
}

fn source_kind(mode: SignatureMode) -> SourceKind {
    match mode {
        SignatureMode::Rich => SourceKind::Plain,
        SignatureMode::Html => SourceKind::Html,
        SignatureMode::Markdown => SourceKind::Markdown,
    }
}

fn mode_value(mode: SignatureMode) -> &'static str {
    match mode {
        SignatureMode::Rich => "rich",
        SignatureMode::Html => "html",
        SignatureMode::Markdown => "markdown",
    }
}

fn mode_of(value: &str) -> Option<SignatureMode> {
    match value {
        "rich" => Some(SignatureMode::Rich),
        "html" => Some(SignatureMode::Html),
        "markdown" => Some(SignatureMode::Markdown),
        _ => None,
    }
}

fn edit_message(err: &EditError) -> SharedString {
    match err {
        EditError::BadType => m::settings_signature_image_type().into(),
        EditError::TooLarge | EditError::TooLargeEncrypted => {
            m::settings_signature_image_size(MAX_IMAGE_BYTES / 1024 / 1024).into()
        }
        _ => m::settings_signature_image_failed().into(),
    }
}

pub struct SignatureEditor {
    account_id: String,
    profile: Arc<ProfileDraft>,
    address: Option<AccountAddress>,
    signer: Option<String>,
    seen: Option<(String, Option<String>)>,
    draft: SignatureDraft,
    locked: bool,
    images: Images,
    editor: Entity<RichEditor>,
    preview: Entity<RichEditor>,
    source: Entity<TextareaState>,
    link: Entity<LinkDialog>,
    shown: String,
    image_busy: bool,
    notice: Option<SharedString>,
    paste_undo: Option<String>,
    undo_timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn resolver(images: &Images) -> thelemail_ui::editor::ImageResolver {
    let images = images.clone();
    Arc::new(move |key| {
        images
            .lock()
            .ok()?
            .get(key)
            .map(|img| ImageSource::Image(img.clone()))
    })
}

impl SignatureEditor {
    pub fn new(
        account_id: String,
        profile: Arc<ProfileDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let images: Images = Arc::default();
        let editor = cx.new(|cx| {
            let mut editor = RichEditor::new(thelemail_editor::Doc::default(), cx);
            editor.set_label(m::settings_signature_body_label());
            editor.set_placeholder(m::settings_signature_placeholder());
            editor.set_accepts_attachments(true);
            editor.set_intercept_paste(true);
            editor.set_image_source(resolver(&images));
            editor
        });
        let preview = cx.new(|cx| {
            let mut preview = RichEditor::new(thelemail_editor::Doc::default(), cx);
            preview.set_label(m::settings_signature_preview());
            preview.set_read_only(true);
            preview.set_image_source(resolver(&images));
            preview
        });
        let source = cx.new(|cx| TextareaState::new(window, cx));
        let link = cx.new(|cx| LinkDialog::new("signature-link", window, cx));
        let subscriptions = vec![
            cx.subscribe_in(
                &editor,
                window,
                |this, _, event: &EditorEvent, window, cx| this.on_editor(event, window, cx),
            ),
            cx.subscribe_in(&source, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_source(cx);
                }
            }),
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
                },
            ),
        ];
        Self {
            account_id,
            profile,
            address: None,
            signer: None,
            seen: None,
            draft: SignatureDraft {
                mode: SignatureMode::Rich,
                source: String::new(),
                body_html: String::new(),
                enabled: true,
                append_on_reply: true,
            },
            locked: false,
            images,
            editor,
            preview,
            source,
            link,
            shown: String::new(),
            image_busy: false,
            notice: None,
            paste_undo: None,
            undo_timer: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn draft(&self) -> &SignatureDraft {
        &self.draft
    }

    pub fn locked(&self) -> bool {
        self.locked
    }

    fn adopt_images(&self, images: Vec<(String, OpenedImage)>) {
        let Ok(mut cache) = self.images.lock() else {
            return;
        };
        for (key, image) in images {
            if let Some(format) = format_of(&image.content_type) {
                cache.insert(key, Arc::new(Image::from_bytes(format, image.bytes)));
            }
        }
    }

    pub fn sync(
        &mut self,
        address: Option<&AccountAddress>,
        signer: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.adopt_images(self.profile.take_images());
        self.signer = signer;
        let Some(address) = address else {
            self.address = None;
            self.seen = None;
            return;
        };
        let Some(view) = self.profile.signature(&address.id) else {
            return;
        };
        let version = self.profile.signature_version(&address.id);
        let key = (address.id.clone(), version);
        let moved = self.address.as_ref().map(|a| &a.id) != Some(&address.id);
        self.address = Some(address.clone());
        self.locked = view.locked;
        if self.seen.as_ref() == Some(&key) || (!moved && view.unsaved) {
            self.seen = Some(key);
            return;
        }
        self.seen = Some(key);
        self.draft = view.draft;
        self.notice = None;
        self.paste_undo = None;
        self.load_content(window, cx);
    }

    fn load_content(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locked = self.locked;
        let html = self.draft.body_html.clone();
        let source = self.draft.source.clone();
        self.editor.update(cx, |editor, cx| {
            editor.set_read_only(locked);
            editor.set_html(&html, cx);
        });
        self.shown = self.editor.read(cx).editor().html();
        self.preview
            .update(cx, |preview, cx| preview.set_html(&html, cx));
        self.source.update(cx, |state, cx| {
            if state.value().as_ref() != source {
                state.set_value(source, window, cx);
            }
        });
        let placeholder = self.source_placeholder();
        self.source.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx)
        });
        cx.notify();
    }

    fn source_placeholder(&self) -> String {
        let email = self
            .address
            .as_ref()
            .map(|a| a.email.clone())
            .unwrap_or_default();
        let signer = self
            .signer
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (self.draft.mode, signer) {
            (SignatureMode::Markdown, Some(name)) => {
                m::settings_signature_placeholder_markdown(name, &email)
            }
            (SignatureMode::Markdown, None) => {
                m::settings_signature_placeholder_markdown_noname(&email)
            }
            (_, Some(name)) => m::settings_signature_placeholder_html(name, &email),
            (_, None) => m::settings_signature_placeholder_html_noname(&email),
        }
    }

    fn emit(&mut self, mode: SignatureMode, source: String, body_html: String, cx: &mut App) {
        let body = if has_renderable_html(&body_html) {
            body_html
        } else {
            String::new()
        };
        self.draft.source = if mode == SignatureMode::Rich && body.is_empty() {
            String::new()
        } else {
            source
        };
        self.draft.mode = mode;
        self.draft.body_html = body;
        self.push(cx);
    }

    fn push(&self, cx: &App) {
        let Some(address) = &self.address else {
            return;
        };
        let _guard = cx.global::<Services>().runtime().enter();
        self.profile.set_signature(
            SignatureAddress {
                id: address.id.clone(),
                alias_id: address.shared_alias_id.clone(),
            },
            self.draft.clone(),
        );
    }

    pub fn set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        self.draft.enabled = on;
        self.push(cx);
        cx.notify();
    }

    pub fn set_append(&mut self, on: bool, cx: &mut Context<Self>) {
        self.draft.append_on_reply = on;
        self.push(cx);
        cx.notify();
    }

    fn on_editor(&mut self, event: &EditorEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.locked {
            return;
        }
        match event {
            EditorEvent::Changed => {
                if self.draft.mode != SignatureMode::Rich {
                    return;
                }
                let html = self.editor.read(cx).editor().html();
                if html == self.shown {
                    return;
                }
                self.shown.clone_from(&html);
                self.emit(SignatureMode::Rich, html.clone(), html, cx);
            }
            EditorEvent::LinkRequested(current) => {
                let current = current.clone();
                self.link
                    .update(cx, |link, cx| link.show(current, window, cx));
            }
            EditorEvent::Pasted(Pasted::Image(image)) => {
                match content_type_of(image.format) {
                    Some(ct) => self.insert_image(image.bytes.clone(), ct, window, cx),
                    None => self.notice = Some(m::settings_signature_image_type().into()),
                }
                cx.notify();
            }
            EditorEvent::Pasted(Pasted::Files(paths)) => {
                if let Some(path) = paths.first().cloned() {
                    self.read_and_insert(path, window, cx);
                }
            }
            EditorEvent::PastedMarkup { html, text } => {
                self.on_paste(html.clone(), text.clone(), window, cx)
            }
        }
    }

    fn on_paste(
        &mut self,
        html: Option<SharedString>,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(html) = html {
            self.adopt_html(html.to_string(), None, window, cx);
            return;
        }
        let kind = detect_source_kind(&text);
        if kind == SourceKind::Plain {
            self.editor
                .update(cx, |editor, cx| editor.paste_plain_text(&text, cx));
            return;
        }
        let previous = self.draft.body_html.clone();
        let rendered = render_source(kind, &text);
        self.adopt_html(rendered, Some(previous), window, cx);
    }

    fn target(&self) -> Option<(String, Option<String>)> {
        self.address
            .as_ref()
            .map(|a| (a.id.clone(), a.shared_alias_id.clone()))
    }

    fn adopt_html(
        &mut self,
        raw: String,
        undo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((address_id, alias_id)) = self.target() else {
            return;
        };
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let clean = sanitize_signature_html(&raw, true);
        task::run_in(
            window,
            cx,
            async move {
                let target = Target {
                    account_id: &account_id,
                    address_id: &address_id,
                    alias_id: alias_id.as_deref(),
                };
                signature_edit::host_images(&core, &target, &clean).await
            },
            move |this, hosted, window, cx| {
                this.adopt_images(hosted.images);
                let mut parts: Vec<String> = Vec::new();
                if hosted.hosted > 0 {
                    parts.push(m::settings_signature_images_copied(hosted.hosted as u64));
                }
                if hosted.failed > 0 {
                    parts.push(m::settings_signature_images_failed(hosted.failed as u64));
                }
                if !parts.is_empty() {
                    this.notice = Some(parts.join(" · ").into());
                }
                this.emit(SignatureMode::Rich, hosted.html.clone(), hosted.html, cx);
                this.load_content(window, cx);
                if let Some(previous) = undo {
                    this.paste_undo = Some(previous);
                    this.undo_timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(UNDO_WINDOW).await;
                        let _ = this.update(cx, |this, cx| {
                            this.paste_undo = None;
                            cx.notify();
                        });
                    }));
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn undo_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(previous) = self.paste_undo.take() else {
            return;
        };
        self.undo_timer = None;
        self.notice = None;
        self.emit(SignatureMode::Rich, previous.clone(), previous, cx);
        self.load_content(window, cx);
    }

    fn on_source(&mut self, cx: &mut Context<Self>) {
        if self.locked || self.draft.mode == SignatureMode::Rich {
            return;
        }
        let source = self.source.read(cx).value().to_string();
        if source == self.draft.source {
            return;
        }
        let mode = self.draft.mode;
        let body = render_source(source_kind(mode), &source);
        self.emit(mode, source, body, cx);
        let html = self.draft.body_html.clone();
        self.preview
            .update(cx, |preview, cx| preview.set_html(&html, cx));
        cx.notify();
    }

    fn switch_mode(&mut self, next: SignatureMode, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.draft.mode;
        if next == current || self.locked {
            return;
        }
        let source = self.draft.source.clone();
        let body = self.draft.body_html.clone();
        match next {
            SignatureMode::Rich => {
                let html = render_source(source_kind(current), &source);
                self.emit(SignatureMode::Rich, source, html, cx);
            }
            SignatureMode::Markdown => {
                let md = if current == SignatureMode::Rich {
                    html_to_markdown(&body)
                } else {
                    source
                };
                let html = render_source(SourceKind::Markdown, &md);
                self.emit(SignatureMode::Markdown, md, html, cx);
            }
            SignatureMode::Html => {
                let html = if current == SignatureMode::Rich {
                    body
                } else {
                    render_source(source_kind(current), &source)
                };
                self.emit(SignatureMode::Html, html.clone(), html, cx);
            }
        }
        self.load_content(window, cx);
    }

    fn pick_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notice = None;
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(m::desktop_signature_choose_image().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.read_and_insert(path, window, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn read_and_insert(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let limit = MAX_IMAGE_BYTES as u64;
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move {
                    let size = std::fs::metadata(&path)?.len();
                    if size > limit {
                        return Ok(None);
                    }
                    std::fs::read(&path).map(Some)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(Some(bytes)) => match signature_edit::image_type(&bytes) {
                        Some(ct) => this.insert_image(bytes, ct, window, cx),
                        None => this.notice = Some(m::settings_signature_image_type().into()),
                    },
                    Ok(None) => this.notice = Some(edit_message(&EditError::TooLarge)),
                    Err(err) => {
                        tracing::warn!("signature: reading the image failed: {err}");
                        this.notice = Some(m::settings_signature_image_failed().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn insert_image(
        &mut self,
        bytes: Vec<u8>,
        content_type: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !ACCEPTED_IMAGE_TYPES.contains(&content_type) {
            self.notice = Some(m::settings_signature_image_type().into());
            return;
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            self.notice = Some(edit_message(&EditError::TooLarge));
            return;
        }
        let Some((address_id, alias_id)) = self.target() else {
            return;
        };
        self.image_busy = true;
        self.notice = None;
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let upload = bytes.clone();
        task::run_in(
            window,
            cx,
            async move {
                let target = Target {
                    account_id: &account_id,
                    address_id: &address_id,
                    alias_id: alias_id.as_deref(),
                };
                signature_edit::upload_image(&core, &target, &upload, content_type).await
            },
            move |this, result, window, cx| {
                this.image_busy = false;
                match result {
                    Ok(key) => {
                        if let Some(format) = format_of(content_type)
                            && let Ok(mut cache) = this.images.lock()
                        {
                            cache.insert(key.clone(), Arc::new(Image::from_bytes(format, bytes)));
                        }
                        this.place_image(key, window, cx);
                    }
                    Err(err) => {
                        tracing::warn!("signature: image upload failed: {err}");
                        this.notice = Some(edit_message(&err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    fn place_image(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.mode == SignatureMode::Rich {
            self.editor.update(cx, |editor, cx| {
                editor.edit(cx, |e| {
                    e.insert_image(thelemail_editor::Image {
                        object_key: key,
                        alt: String::new(),
                        width: None,
                        content_id: None,
                    })
                })
            });
            return;
        }
        let tag = format!(r#"<img data-thelemail-sig-image="{key}" src="" alt="">"#);
        let source = &self.draft.source;
        let joiner = if source.is_empty() || source.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let next = format!("{source}{joiner}{tag}");
        let mode = self.draft.mode;
        let body = render_source(source_kind(mode), &next);
        self.emit(mode, next, body, cx);
        self.load_content(window, cx);
    }
}

impl Render for SignatureEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let locked = self.locked;
        let mode = self.draft.mode;
        let this = cx.weak_entity();
        let modes = Segmented::new(
            "signature-mode",
            vec![
                SegmentOption::new("rich", m::settings_signature_mode_rich()),
                SegmentOption::new("html", "HTML"),
                SegmentOption::new("markdown", "Markdown"),
            ],
        )
        .value(Some(mode_value(mode)))
        .label(m::settings_signature_mode_aria())
        .disabled(locked)
        .theme(theme)
        .on_change({
            let this = this.clone();
            move |value, window, cx| {
                if let Some(next) = mode_of(&value) {
                    let _ = this.update(cx, |this, cx| this.switch_mode(next, window, cx));
                }
            }
        });
        let image_button = {
            let this = this.clone();
            Button::new("signature-image")
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::Image)
                .tooltip(m::settings_signature_insert_image())
                .busy(self.image_busy)
                .disabled(locked)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_image(window, cx));
                })
        };
        let frame = |child: AnyElement, height: f32| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .h(px(height))
                .overflow_hidden()
                .face(
                    Face::new(theme.color(ColorToken::BgRaised))
                        .edge(theme.color(ColorToken::BorderStrong)),
                )
                .child(child)
        };
        let body: AnyElement = if mode == SignatureMode::Rich {
            frame(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(
                        ScrollArea::vertical("signature-scroll")
                            .flex_1()
                            .min_h_0()
                            .theme(theme)
                            .content(|d| d.flex().flex_col().flex_grow(1.0))
                            .child(self.editor.clone()),
                    )
                    .when(!locked, |el| {
                        el.child(
                            div().flex_none().px(px(12.0)).child(
                                EditorToolbar::new("signature-toolbar", self.editor.clone())
                                    .inline_only()
                                    .extra(image_button),
                            ),
                        )
                    })
                    .into_any_element(),
                EDITOR_HEIGHT + 44.0,
            )
            .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(div().flex().child(image_button))
                .child(
                    TextArea::new("signature-source", &self.source)
                        .mono()
                        .disabled(locked)
                        .label(m::settings_signature_source_aria())
                        .theme(theme),
                )
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(11.5 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(m::settings_signature_preview().to_uppercase()),
                )
                .child(frame(
                    ScrollArea::vertical("signature-preview-scroll")
                        .flex_1()
                        .min_h_0()
                        .theme(theme)
                        .content(|d| d.flex().flex_col().flex_grow(1.0))
                        .child(self.preview.clone())
                        .into_any_element(),
                    PREVIEW_HEIGHT,
                ))
                .into_any_element()
        };
        let note: AnyElement = match (&self.paste_undo, &self.notice) {
            (Some(_), _) => {
                let this = this.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(Text::new(
                        "signature-pasted".into(),
                        m::settings_signature_pasted().into(),
                    ))
                    .child(
                        Link::new("signature-undo", m::settings_signature_undo())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.undo_paste(window, cx));
                            }),
                    )
                    .into_any_element()
            }
            (None, Some(notice)) => div()
                .child(Text::new("signature-notice".into(), notice.clone()))
                .into_any_element(),
            (None, None) => div().into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().flex().child(modes))
            .when(locked, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Icon::hidden(IconName::Secure).size(14.0))
                        .child(Text::new(
                            "signature-locked".into(),
                            m::settings_signature_locked().into(),
                        )),
                )
            })
            .child(body)
            .child(
                div()
                    .h(px(NOTE_HEIGHT))
                    .min_w_0()
                    .overflow_hidden()
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.5 * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(note),
            )
            .child(self.link.clone())
    }
}
