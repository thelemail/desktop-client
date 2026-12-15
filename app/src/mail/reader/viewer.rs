use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, FocusHandle, FontWeight, ImageSource, InteractiveElement,
    IntoElement, KeyDownEvent, ListAlignment, ListState, ParentElement, RenderImage, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, img, list,
};
use smallvec::SmallVec;
use thelemail_core::attachments::image::{self as decoder, ImageError};
use thelemail_core::attachments::kind::{self, PreviewKind};
use thelemail_core::attachments::pdf::{self as pdf_preview, Event as PdfEvent};
use thelemail_core::attachments::{self as att, AttError, Frame, Item};
use thelemail_core::ocr_text::ScanTarget;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::Lightbox;
use thelemail_ui::scroll_area::{Axis, ScrollArea};
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_MD};

use super::Reader;
use super::attachments::{self, Listing, RowState, kind_colors, kind_icon, size_text};
use super::pdf_view::{self, PdfDoc, RAIL};
use super::scan_langs::{self, ScanPanel};

const STEPS: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
const WIDTH: f32 = 960.0;
const EDGE: f32 = 24.0;
const HEAD: f32 = 62.0;
const ACCENT: f32 = 3.0;
const PAD: f32 = 20.0;
const TEXT_CHUNK_LINES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    Fit,
    Scale(f32),
}

pub enum Content {
    Loading,
    Image {
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    },
    Text(Rc<Vec<SharedString>>, ListState),
    Pdf(Box<PdfDoc>),
    Password,
    Unsupported,
    TooLarge,
    Failed,
    Error(AttError),
}

pub struct Viewer {
    pub(super) message_id: String,
    items: Vec<Item>,
    index: usize,
    zoom: Zoom,
    content: Content,
    focus: FocusHandle,
    attempt: u64,
    pub(super) scan: Option<ScanPanel>,
}

impl Viewer {
    fn item(&self) -> &Item {
        &self.items[self.index.min(self.items.len() - 1)]
    }

    pub(super) fn scan_target(&self) -> ScanTarget {
        let item = self.item();
        let filename = item.header.as_ref().map(|h| h.filename.clone());
        let nth = filename.as_ref().map_or(0, |name| {
            self.items
                .iter()
                .take_while(|i| i.id != item.id)
                .filter(|i| i.header.as_ref().is_some_and(|h| &h.filename == name))
                .count() as i64
        });
        ScanTarget {
            message_id: self.message_id.clone(),
            attachment_id: item.id.clone(),
            filename,
            nth,
        }
    }

    fn name(&self) -> String {
        match &self.item().header {
            Some(h) if !h.filename.is_empty() => h.filename.clone(),
            _ => "attachment".to_owned(),
        }
    }
}

enum Loaded {
    Image(decoder::Decoded),
    Text(String),
    Pdf(Arc<Frame>),
    Unsupported,
    TooLarge,
    Failed,
    Error(AttError),
}

fn chunks(text: &str) -> Vec<SharedString> {
    let text = text.replace('\t', "    ");
    let lines: Vec<&str> = text.split('\n').collect();
    lines
        .chunks(TEXT_CHUNK_LINES)
        .map(|c| SharedString::from(c.join("\n")))
        .collect()
}

fn render_image(decoded: decoder::Decoded) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.bgra)?;
    let frames: SmallVec<[image::Frame; 1]> = SmallVec::from_elem(image::Frame::new(buffer), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

pub fn fit_scale(width: u32, height: u32, stage_w: f32, stage_h: f32) -> f32 {
    if width == 0 || height == 0 {
        return 1.0;
    }
    (stage_w / width as f32)
        .min(stage_h / height as f32)
        .clamp(0.01, 1.0)
}

pub fn step_zoom(current: f32, inward: bool) -> f32 {
    if inward {
        STEPS
            .iter()
            .copied()
            .find(|s| *s > current + 0.001)
            .unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < current - 0.001)
            .unwrap_or(STEPS[0])
    }
}

impl Reader {
    pub(super) fn open_viewer(
        &mut self,
        message_id: &str,
        attachment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Listing::Ready(rows)) = self
            .open
            .as_ref()
            .and_then(|o| o.attachments.get(message_id))
        else {
            return;
        };
        let items: Vec<Item> = rows
            .iter()
            .filter(|r| r.previewable())
            .map(|r| r.item.clone())
            .collect();
        let Some(index) = items.iter().position(|i| i.id == attachment_id) else {
            return;
        };
        self.close_viewer_images();
        self.viewer = Some(Viewer {
            message_id: message_id.to_owned(),
            items,
            index,
            zoom: Zoom::Fit,
            content: Content::Loading,
            focus: cx.focus_handle(),
            attempt: 0,
            scan: None,
        });
        self.load_viewer(window, cx);
        cx.notify();
    }

    pub(super) fn close_viewer(&mut self, cx: &mut Context<Self>) {
        self.close_viewer_images();
        self.viewer = None;
        cx.notify();
    }

    fn close_viewer_images(&mut self) {
        if let Some(viewer) = self.viewer.take() {
            self.retire_content(viewer.content);
        }
    }

    fn retire_content(&mut self, content: Content) {
        match content {
            Content::Image { image, .. } => self.retired.push(image),
            Content::Pdf(mut doc) => self.retired.extend(doc.take_images()),
            _ => {}
        }
    }

    fn set_content(&mut self, content: Content) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let old = std::mem::replace(&mut viewer.content, content);
        self.retire_content(old);
    }

    fn start_pdf(
        &mut self,
        frame: Arc<Frame>,
        attempt: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (session, events) = pdf_preview::open(frame);
        self.set_content(Content::Pdf(Box::new(PdfDoc::new(session))));
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let applied = this.update(cx, |r, cx| r.pdf_event(attempt, event, cx));
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn pdf_doc(&mut self, attempt: Option<u64>) -> Option<&mut PdfDoc> {
        let viewer = self.viewer.as_mut()?;
        if attempt.is_some_and(|a| a != viewer.attempt) {
            return None;
        }
        match &mut viewer.content {
            Content::Pdf(doc) => Some(doc),
            _ => None,
        }
    }

    fn pdf_event(&mut self, attempt: u64, event: PdfEvent, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf_doc(Some(attempt)) else {
            return;
        };
        match event {
            PdfEvent::Opened(sizes) => doc.opened(sizes),
            PdfEvent::Page {
                id,
                width,
                height,
                bgra,
            } => match doc.deliver(id, width, height, bgra) {
                Some(Some(old)) => self.retired.push(old),
                Some(None) => {}
                None => return,
            },
            PdfEvent::PageFailed { id } => {
                if !doc.fail(id) {
                    return;
                }
            }
            PdfEvent::Password => self.set_content(Content::Password),
            PdfEvent::Failed => self.set_content(Content::Failed),
        }
        cx.notify();
    }

    pub(super) fn pdf_zoom(&mut self, inward: Option<bool>, cx: &mut Context<Self>) {
        let Some(doc) = self.pdf_doc(None) else {
            return;
        };
        let zoom = match inward {
            Some(inward) => pdf_view::zoom_step(doc.zoom(), inward),
            None => pdf_view::DEFAULT_ZOOM,
        };
        doc.set_zoom(zoom);
        cx.notify();
    }

    pub(super) fn pdf_go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(doc) = self.pdf_doc(None) {
            doc.go_to(page);
            cx.notify();
        }
    }

    fn pdf_scroll(&mut self, key: &str, window: &Window, cx: &mut Context<Self>) -> bool {
        let (_, height) = stage(window);
        let Some(doc) = self.pdf_doc(None) else {
            return false;
        };
        match key {
            "pagedown" | "space" => doc.scroll_pages(height * 0.9),
            "pageup" => doc.scroll_pages(-height * 0.9),
            "down" => doc.scroll_pages(48.0),
            "up" => doc.scroll_pages(-48.0),
            "home" => doc.go_to(0),
            "end" => doc.go_to(doc.count().saturating_sub(1)),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn load_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.zoom = Zoom::Fit;
        viewer.attempt += 1;
        let item = viewer.item().clone();
        let (message, attempt, wanted) =
            (viewer.message_id.clone(), viewer.attempt, item.id.clone());
        let target = viewer.scan_target();
        let scan = self.scan_panel_for(&target, cx);
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.scan = scan;
        }
        self.set_content(Content::Loading);
        let header = item.header.clone();
        let preview = header
            .as_ref()
            .and_then(|h| kind::preview_kind(&h.content_type, &h.filename));
        let core = Self::core(cx);
        let account = self.account_id.clone();
        self.request(
            window,
            cx,
            async move {
                let (Some(header), Some(preview)) = (header, preview) else {
                    return Loaded::Unsupported;
                };
                if header.size > preview.max_bytes() {
                    return Loaded::TooLarge;
                }
                let frame = match att::frame(&core, &account, &message, &item).await {
                    Ok(frame) => frame,
                    Err(err) => return Loaded::Error(err),
                };
                if frame.payload.len() as u64 > preview.max_bytes() {
                    return Loaded::TooLarge;
                }
                let format = kind::image_format(&header.content_type, &header.filename);
                let work =
                    match preview {
                        PreviewKind::Pdf => return Loaded::Pdf(frame),
                        PreviewKind::Text => tokio::task::spawn_blocking(move || {
                            Loaded::Text(att::text(&frame.payload))
                        }),
                        PreviewKind::Image => tokio::task::spawn_blocking(move || {
                            match decoder::decode(&frame.payload, &format) {
                                Ok(decoded) => Loaded::Image(decoded),
                                Err(ImageError::Unsupported) => Loaded::Unsupported,
                                Err(ImageError::TooLarge) => Loaded::TooLarge,
                                Err(ImageError::Invalid) => Loaded::Failed,
                            }
                        }),
                    };
                work.await.unwrap_or(Loaded::Failed)
            },
            move |this, loaded, window, cx| {
                let current = this
                    .viewer
                    .as_ref()
                    .is_some_and(|v| v.attempt == attempt && v.item().id == wanted);
                if !current {
                    return;
                }
                let content = match loaded {
                    Loaded::Image(decoded) => {
                        let (width, height) = (decoded.width, decoded.height);
                        match render_image(decoded) {
                            Some(image) => Content::Image {
                                image,
                                width,
                                height,
                            },
                            None => Content::Failed,
                        }
                    }
                    Loaded::Text(text) => {
                        let parts = chunks(&text);
                        let state = ListState::new(parts.len(), ListAlignment::Top, px(600.0));
                        Content::Text(Rc::new(parts), state)
                    }
                    Loaded::Pdf(frame) => {
                        this.start_pdf(frame, attempt, window, cx);
                        cx.notify();
                        return;
                    }
                    Loaded::Unsupported => Content::Unsupported,
                    Loaded::TooLarge => Content::TooLarge,
                    Loaded::Failed => Content::Failed,
                    Loaded::Error(err) => Content::Error(err),
                };
                this.set_content(content);
                cx.notify();
            },
        );
    }

    fn step_viewer(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let len = viewer.items.len() as isize;
        if len < 2 {
            return;
        }
        viewer.index = ((viewer.index as isize + delta + len) % len) as usize;
        self.load_viewer(window, cx);
        cx.notify();
    }

    fn retry_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load_viewer(window, cx);
        cx.notify();
    }

    fn fit_of(&self, window: &Window) -> Option<f32> {
        let viewer = self.viewer.as_ref()?;
        let Content::Image { width, height, .. } = &viewer.content else {
            return None;
        };
        let (stage_w, stage_h) = stage(window);
        Some(fit_scale(
            *width,
            *height,
            stage_w - PAD * 2.0,
            stage_h - PAD * 2.0,
        ))
    }

    fn zoom_viewer(&mut self, zoom: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pdf_doc(None).is_some() {
            if zoom.is_some() {
                self.pdf_zoom(zoom, cx);
            }
            return;
        }
        let fit = self.fit_of(window);
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let Some(fit) = fit else {
            return;
        };
        let current = match viewer.zoom {
            Zoom::Fit => fit,
            Zoom::Scale(s) => s,
        };
        viewer.zoom = match zoom {
            Some(inward) => Zoom::Scale(step_zoom(current, inward)),
            None => match viewer.zoom {
                Zoom::Fit => Zoom::Scale(1.0),
                Zoom::Scale(_) => Zoom::Fit,
            },
        };
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) {
        if self.pdf_doc(None).is_some() {
            self.pdf_zoom(None, cx);
            return;
        }
        if let Some(viewer) = self.viewer.as_mut() {
            viewer.zoom = zoom;
            cx.notify();
        }
    }

    fn viewer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        if matches!(key, "escape" | "tab") {
            return;
        }
        let secondary = stroke.modifiers.secondary(cx);
        let bare = !stroke.modifiers.alt && !stroke.modifiers.control && !stroke.modifiers.platform;
        if bare && !stroke.modifiers.shift && self.pdf_scroll(key, window, cx) {
            cx.stop_propagation();
            return;
        }
        match key {
            "left" if bare => self.step_viewer(-1, window, cx),
            "right" if bare => self.step_viewer(1, window, cx),
            "=" | "+" if secondary => self.zoom_viewer(Some(true), window, cx),
            "-" if secondary => self.zoom_viewer(Some(false), window, cx),
            "0" if secondary => self.set_zoom(Zoom::Scale(1.0), cx),
            "9" if secondary => self.set_zoom(Zoom::Fit, cx),
            _ if stroke.modifiers.platform || stroke.modifiers.control => return,
            _ => {}
        }
        cx.stop_propagation();
    }

    fn save_from_viewer(&mut self, open_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        let (message, id) = (viewer.message_id.clone(), viewer.item().id.clone());
        self.save_attachment(&message, &id, open_after, window, cx);
    }

    fn viewer_saving(&self) -> bool {
        let Some(viewer) = self.viewer.as_ref() else {
            return false;
        };
        match self
            .open
            .as_ref()
            .and_then(|o| o.attachments.get(&viewer.message_id))
        {
            Some(Listing::Ready(rows)) => rows
                .iter()
                .any(|r| r.item.id == viewer.item().id && r.saving && r.state == RowState::Ready),
            _ => false,
        }
    }
}

fn stage(window: &Window) -> (f32, f32) {
    let viewport = window.viewport_size();
    let (vw, vh) = (
        thelemail_ui::zoom::unzoom(viewport.width),
        thelemail_ui::zoom::unzoom(viewport.height),
    );
    let width = WIDTH.min(vw - EDGE * 2.0) - 2.0;
    let height = (vh * 0.9).min(vh - EDGE * 2.0) - 2.0 - ACCENT - HEAD;
    (width.max(1.0), height.max(1.0))
}

fn eid(name: &'static str, key: &str) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(key.to_owned()),
    )
}

fn note(theme: Theme, text: impl Into<SharedString>, danger: bool) -> gpui_kit::Div {
    div()
        .m_auto()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.0))
        .p(px(32.0))
        .max_w(px(420.0))
        .font_family(FONT_SANS.name)
        .text_size(px(13.5 * FONT_SANS.size_adjust))
        .text_color(theme.color(if danger {
            ColorToken::Danger700
        } else {
            ColorToken::FgMuted
        }))
        .child(text.into())
}

pub fn render(
    reader: &mut Reader,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    let saving = reader.viewer_saving();
    let fit = reader.fit_of(window);
    let (stage_w, stage_h) = stage(window);
    let dpr = window.scale_factor();
    let mut retired = Vec::new();
    if let Some(Viewer {
        content: Content::Pdf(doc),
        ..
    }) = reader.viewer.as_mut()
    {
        let column = stage_w - if doc.has_rail() { RAIL } else { 0.0 };
        doc.layout(column, dpr);
        retired = doc.sync(stage_h, stage_h);
    }
    reader.retired.extend(retired);
    let viewer = reader.viewer.as_ref()?;
    let c = |t| theme.color(t);
    let this = cx.entity().downgrade();
    let name = viewer.name();
    let item = viewer.item();
    let key = item.id.clone();
    let file_kind = kind::file_kind(&name);
    let (icon_bg, icon_fg) = kind_colors(file_kind, &theme);
    let total = viewer.items.len();
    let mut sub = size_text(item.size());
    if total > 1 {
        sub = format!(
            "{sub} · {}",
            m::mail_preview_position(viewer.index as u64 + 1, total as u64)
        );
    }
    let is_image = matches!(viewer.content, Content::Image { .. });
    let scale = match (viewer.zoom, fit) {
        (Zoom::Scale(s), _) => s,
        (Zoom::Fit, Some(f)) => f,
        (Zoom::Fit, None) => 1.0,
    };
    let button = |id: &'static str, icon: IconName, label: &'static str| {
        Button::new(eid(id, &key))
            .ghost()
            .size(Size::IconSm)
            .icon(icon)
            .tooltip(label)
            .accessibility_label(label)
            .theme(theme)
    };
    let listen = |f: fn(&mut Reader, &mut Window, &mut Context<Reader>)| {
        let this = this.clone();
        move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut gpui_kit::App| {
            this.update(cx, |r, cx| f(r, window, cx)).ok();
        }
    };
    let toggle_label = if viewer.zoom == Zoom::Fit {
        m::mail_preview_actual_size()
    } else {
        m::mail_preview_fit()
    };
    let head = div()
        .flex_none()
        .h(px(HEAD))
        .flex()
        .items_center()
        .gap(px(8.0))
        .pl(px(18.0))
        .pr(px(16.0))
        .border_b_1()
        .border_color(c(ColorToken::Border))
        .child(
            div()
                .flex_none()
                .size(px(34.0))
                .mr(px(4.0))
                .rounded(px(RADIUS_MD))
                .flex()
                .items_center()
                .justify_center()
                .bg(icon_bg)
                .child(Icon::hidden(kind_icon(file_kind)).size(17.0).color(icon_fg)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(15.0 * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ColorToken::FgStrong))
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(name.clone()),
                )
                .child(
                    div()
                        .font_family(FONT_MONO.name)
                        .text_size(px(11.0 * FONT_MONO.size_adjust))
                        .text_color(c(ColorToken::FgMuted))
                        .child(sub),
                ),
        )
        .when(is_image, |el| {
            el.child(
                button(
                    "att-viewer-zoom-out",
                    IconName::MagnifyingGlassMinus,
                    m::mail_preview_zoom_out(),
                )
                .disabled(scale <= STEPS[0] + 0.001)
                .on_click(listen(|r, w, cx| r.zoom_viewer(Some(false), w, cx))),
            )
            .child(
                button(
                    "att-viewer-zoom-in",
                    IconName::MagnifyingGlassPlus,
                    m::mail_preview_zoom_in(),
                )
                .disabled(scale >= STEPS[STEPS.len() - 1] - 0.001)
                .on_click(listen(|r, w, cx| r.zoom_viewer(Some(true), w, cx))),
            )
            .child(
                button(
                    "att-viewer-fit",
                    if viewer.zoom == Zoom::Fit {
                        IconName::Expand
                    } else {
                        IconName::Compress
                    },
                    toggle_label,
                )
                .on_click(listen(|r, w, cx| r.zoom_viewer(None, w, cx))),
            )
        })
        .when(total > 1, |el| {
            el.child(
                button(
                    "att-viewer-prev",
                    IconName::ChevronLeft,
                    m::mail_preview_prev(),
                )
                .on_click(listen(|r, w, cx| r.step_viewer(-1, w, cx))),
            )
            .child(
                button(
                    "att-viewer-next",
                    IconName::ChevronRight,
                    m::mail_preview_next(),
                )
                .on_click(listen(|r, w, cx| r.step_viewer(1, w, cx))),
            )
        })
        .when_some(viewer.scan.as_ref(), |el, panel| {
            el.child(scan_langs::control(panel, &key, theme, this.clone()))
        })
        .child(
            button(
                "att-viewer-open",
                IconName::ArrowUpRightFromSquare,
                m::common_open(),
            )
            .disabled(saving)
            .on_click(listen(|r, w, cx| r.save_from_viewer(true, w, cx))),
        )
        .child(
            button(
                "att-viewer-download",
                IconName::Download,
                if saving {
                    m::mail_attach_downloading()
                } else {
                    m::mail_attach_download()
                },
            )
            .busy(saving)
            .on_click(listen(|r, w, cx| r.save_from_viewer(false, w, cx))),
        )
        .child(
            button("att-viewer-close", IconName::Xmark, m::common_close())
                .on_click(listen(|r, _, cx| r.close_viewer(cx))),
        );

    let body = match &viewer.content {
        Content::Loading => note(theme, m::mail_preview_loading(), false).child(Spinner::new(
            eid("att-viewer-spin", &key),
            18.0,
            c(ColorToken::FgMuted),
        )),
        Content::Image {
            image,
            width,
            height,
        } => {
            let (w, h) = (*width as f32 * scale, *height as f32 * scale);
            let picture = div()
                .id(eid("att-viewer-image", &key))
                .role(Role::Image)
                .aria_label(name.clone())
                .flex_none()
                .w(px(w))
                .h(px(h))
                .cursor_pointer()
                .on_click(listen(|r, w, cx| r.zoom_viewer(None, w, cx)))
                .child(img(ImageSource::Render(image.clone())).size_full());
            let (stage_w, stage_h) = stage(window);
            let fits = w <= stage_w - PAD * 2.0 + 0.5 && h <= stage_h - PAD * 2.0 + 0.5;
            let stage_el = div()
                .flex_1()
                .min_h_0()
                .flex()
                .bg(c(ColorToken::BorderStrong));
            if fits {
                stage_el.items_center().justify_center().child(picture)
            } else {
                stage_el.child(
                    ScrollArea::new(eid("att-viewer-scroll", &key), Axis::Both)
                        .size_full()
                        .content(|el| el.p(px(PAD)))
                        .theme(theme)
                        .child(picture),
                )
            }
        }
        Content::Text(parts, state) => {
            let parts = parts.clone();
            let fg = c(ColorToken::Fg);
            div().flex_1().min_h_0().bg(c(ColorToken::BgSunken)).child(
                list(state.clone(), move |ix, _, _| {
                    div()
                        .w_full()
                        .px(px(PAD))
                        .when(ix == 0, |el| el.pt(px(16.0)))
                        .font_family(FONT_MONO.name)
                        .text_size(px(12.5 * FONT_MONO.size_adjust))
                        .line_height(gpui_kit::relative(1.65))
                        .text_color(fg)
                        .child(parts[ix].clone())
                        .into_any_element()
                })
                .size_full(),
            )
        }
        Content::Pdf(doc) if doc.is_open() => pdf_view::render(doc, &key, theme, this.clone()),
        Content::Pdf(_) => note(theme, m::mail_preview_loading(), false).child(Spinner::new(
            eid("att-viewer-spin", &key),
            18.0,
            c(ColorToken::FgMuted),
        )),
        Content::Password => note(theme, m::mail_preview_pdf_password(), false),
        Content::Unsupported => note(theme, m::mail_preview_unsupported(), false),
        Content::TooLarge => note(theme, m::mail_preview_too_large(), false),
        Content::Failed => note(theme, m::mail_preview_failed(), false),
        Content::Error(err) => note(theme, attachments::error_text(*err), true).child(
            Button::new(eid("att-viewer-retry", &key))
                .size(Size::Sm)
                .label(m::common_retry())
                .theme(theme)
                .on_click(listen(|r, w, cx| r.retry_viewer(w, cx))),
        ),
    };
    let body = match &viewer.content {
        Content::Image { .. } | Content::Text(..) => body,
        Content::Pdf(doc) if doc.is_open() => body,
        _ => div()
            .flex_1()
            .min_h_0()
            .flex()
            .bg(c(ColorToken::BgSunken))
            .child(body),
    };
    let close = this.clone();
    Some(
        Lightbox::new("att-viewer")
            .open(true)
            .width(WIDTH)
            .label(name)
            .initial_focus(&viewer.focus)
            .on_close(move |_, cx| {
                close.update(cx, |r, cx| r.close_viewer(cx)).ok();
            })
            .theme(theme)
            .child(
                div()
                    .id("att-viewer-keys")
                    .track_focus(&viewer.focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_key_down(cx.listener(|r, event: &KeyDownEvent, window, cx| {
                        r.viewer_key(event, window, cx)
                    }))
                    .child(head)
                    .child(body),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_never_upscales_and_keeps_the_aspect() {
        assert_eq!(fit_scale(100, 50, 800.0, 600.0), 1.0);
        assert_eq!(fit_scale(1600, 800, 800.0, 600.0), 0.5);
        assert_eq!(fit_scale(1000, 3000, 800.0, 600.0), 0.2);
    }

    #[test]
    fn zoom_steps_move_to_the_next_stop() {
        assert_eq!(step_zoom(0.33, true), 0.5);
        assert_eq!(step_zoom(0.33, false), 0.25);
        assert_eq!(step_zoom(1.0, true), 1.25);
        assert_eq!(step_zoom(4.0, true), 4.0);
        assert_eq!(step_zoom(0.25, false), 0.25);
    }

    #[test]
    fn text_is_split_into_line_chunks() {
        let text = (0..130)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let parts = chunks(&text);
        assert_eq!(parts.len(), 3);
        assert!(parts[0].starts_with("0\n1\n"));
        assert!(parts[2].ends_with("129"));
        assert_eq!(chunks("a\tb")[0].as_ref(), "a    b");
    }
}
