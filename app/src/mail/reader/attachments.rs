use std::path::PathBuf;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Text, Window, div,
};
use thelemail_core::api::messages::AttachmentDetail;
use thelemail_core::attachments::kind::{self, FileKind};
use thelemail_core::attachments::{self as att, AttError, Item};
use thelemail_core::shell;
use thelemail_i18n::m;
use thelemail_ui::a11y::{KeyRingExt as _, keyed_focus};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Tip, Toast, Toasts, Tooltipped as _};
use thelemail_ui::skeleton::Skeleton;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_MD, RADIUS_XS};

use super::{BodyState, Reader};
use crate::secure;
use crate::services::Services;

const CARD_WIDTH: f32 = 300.0;

#[derive(Debug, Clone)]
pub enum Listing {
    Loading,
    Ready(Vec<Row>),
    Failed,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub item: Item,
    pub state: RowState,
    pub saving: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Loading,
    Ready,
    Error(AttError),
}

impl Row {
    pub fn name(&self) -> String {
        match &self.item.header {
            Some(h) if !h.filename.is_empty() => h.filename.clone(),
            _ => "attachment".to_owned(),
        }
    }

    pub fn previewable(&self) -> bool {
        self.state == RowState::Ready
            && self
                .item
                .header
                .as_ref()
                .is_some_and(|h| kind::can_preview(&h.content_type, &h.filename, h.size))
    }
}

pub fn error_text(err: AttError) -> &'static str {
    match err {
        AttError::Locked => m::mail_attach_err_locked(),
        AttError::Network => m::mail_attach_err_network(),
        AttError::NoKey => m::mail_attach_err_no_key(),
        AttError::Damaged => m::mail_attach_err_damaged(),
        AttError::Decrypt => m::mail_attach_err_decrypt(),
    }
}

pub fn size_text(n: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * 1024;
    if n >= MB {
        m::mail_size_mb(format!("{:.1}", n as f64 / MB as f64))
    } else if n >= KB {
        m::mail_size_kb(format!("{:.1}", n as f64 / KB as f64))
    } else {
        m::mail_size_bytes(n)
    }
}

pub fn kind_icon(kind: FileKind) -> IconName {
    match kind {
        FileKind::Image => IconName::Image,
        FileKind::Pdf | FileKind::Doc => IconName::FileLines,
        FileKind::Sheet => IconName::FileSpreadsheet,
        FileKind::Slides => IconName::PresentationScreen,
        FileKind::Zip => IconName::FileZipper,
        FileKind::Video => IconName::FileVideo,
        FileKind::Audio => IconName::FileAudio,
        FileKind::File => IconName::File,
    }
}

pub fn kind_colors(kind: FileKind, theme: &Theme) -> (gpui_kit::Hsla, gpui_kit::Hsla) {
    let pair = |bg, fg| (theme.color(bg), theme.color(fg));
    match kind {
        FileKind::Pdf => pair(ColorToken::Danger100, ColorToken::Danger700),
        FileKind::Doc => pair(ColorToken::Info100, ColorToken::Info700),
        FileKind::Sheet => pair(ColorToken::Success100, ColorToken::Success700),
        FileKind::Image => pair(ColorToken::Pine100, ColorToken::Pine700),
        _ => pair(ColorToken::BgSunken, ColorToken::FgMuted),
    }
}

fn eid(name: &'static str, key: &str) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(key.to_owned()),
    )
}

impl Reader {
    fn attachment_targets(&self) -> Vec<(String, Vec<AttachmentDetail>, bool)> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        self.visible_bodies()
            .into_iter()
            .filter(|id| !open.attachments.contains_key(id))
            .filter_map(|id| {
                let known = open
                    .thread()
                    .and_then(|v| v.details.iter().find(|d| d.id == id))
                    .map(|d| d.attachments.clone())
                    .unwrap_or_default();
                let counted = open
                    .thread()
                    .and_then(|v| v.entries.iter().find(|e| e.row.id == id))
                    .map(|e| &e.row)
                    .or(open.row.as_ref().filter(|r| r.id == id))
                    .is_some_and(|r| r.attachment_count > 0 && !r.is_fallback());
                (counted || known.iter().any(|a| !a.is_inline)).then_some((id, known, counted))
            })
            .collect()
    }

    pub(super) fn ensure_attachments(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, known, expected) in self.attachment_targets() {
            let Some(open) = self.open.as_mut() else {
                return;
            };
            open.attachments.insert(id.clone(), Listing::Loading);
            let core = Self::core(cx);
            let account = self.account_id.clone();
            let target = id.clone();
            self.request(
                window,
                cx,
                async move { att::list(&core, &account, &target, &known, expected).await },
                move |this, listed, window, cx| {
                    let Some(open) = this.open.as_mut() else {
                        return;
                    };
                    let listing = match listed {
                        Ok(items) => Listing::Ready(
                            items
                                .into_iter()
                                .filter(Item::listed)
                                .map(|item| Row {
                                    state: if item.header.is_some() {
                                        RowState::Ready
                                    } else {
                                        RowState::Loading
                                    },
                                    item,
                                    saving: false,
                                })
                                .collect(),
                        ),
                        Err(_) => Listing::Failed,
                    };
                    open.attachments.insert(id.clone(), listing);
                    this.load_headers(&id, window, cx);
                    cx.notify();
                },
            );
        }
    }

    fn load_inline(
        &mut self,
        message_id: &str,
        item: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let message = message_id.to_owned();
        let target = message.clone();
        self.request(
            window,
            cx,
            async move { att::inline_image(&core, &account, &target, &item).await },
            move |this, image, window, cx| {
                if let Ok(Some((cid, part))) = image {
                    this.add_inline_image(&message, cid, part, window, cx);
                }
            },
        );
    }

    fn load_headers(&mut self, message_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Listing::Ready(rows)) = self
            .open
            .as_ref()
            .and_then(|o| o.attachments.get(message_id))
        else {
            return;
        };
        let pending: Vec<Item> = rows
            .iter()
            .filter(|r| r.state == RowState::Loading)
            .map(|r| r.item.clone())
            .collect();
        for item in pending {
            let core = Self::core(cx);
            let account = self.account_id.clone();
            let message = message_id.to_owned();
            let target = item.clone();
            self.request(
                window,
                cx,
                async move { att::header(&core, &account, &message, &target).await },
                {
                    let message = message_id.to_owned();
                    move |this, header, window, cx| {
                        let Some(Listing::Ready(rows)) = this
                            .open
                            .as_mut()
                            .and_then(|o| o.attachments.get_mut(&message))
                        else {
                            return;
                        };
                        match header {
                            Ok(header) if header.is_inline() => {
                                rows.retain(|r| r.item.id != item.id);
                                if att::inline_cid(&header).is_some() {
                                    this.load_inline(&message, item.clone(), window, cx);
                                }
                            }
                            Ok(header) => {
                                if let Some(row) = rows.iter_mut().find(|r| r.item.id == item.id) {
                                    row.item.header = Some(header);
                                    row.state = RowState::Ready;
                                }
                            }
                            Err(err) => {
                                if let Some(row) = rows.iter_mut().find(|r| r.item.id == item.id) {
                                    row.state = RowState::Error(err);
                                }
                            }
                        }
                        cx.notify();
                    }
                },
            );
        }
    }

    pub(super) fn retry_attachment(
        &mut self,
        message_id: &str,
        attachment_id: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match attachment_id {
            None => {
                open.attachments.remove(message_id);
                self.ensure_attachments(window, cx);
            }
            Some(id) => {
                if let Some(Listing::Ready(rows)) = open.attachments.get_mut(message_id)
                    && let Some(row) = rows.iter_mut().find(|r| r.item.id == id)
                {
                    row.state = RowState::Loading;
                }
                self.load_headers(message_id, window, cx);
            }
        }
        cx.notify();
    }

    fn row(&self, message_id: &str, attachment_id: &str) -> Option<&Row> {
        match self.open.as_ref()?.attachments.get(message_id)? {
            Listing::Ready(rows) => rows.iter().find(|r| r.item.id == attachment_id),
            _ => None,
        }
    }

    fn set_saving(&mut self, message_id: &str, attachment_id: &str, saving: bool) {
        if let Some(Listing::Ready(rows)) = self
            .open
            .as_mut()
            .and_then(|o| o.attachments.get_mut(message_id))
            && let Some(row) = rows.iter_mut().find(|r| r.item.id == attachment_id)
        {
            row.saving = saving;
        }
    }

    pub(super) fn save_attachment(
        &mut self,
        message_id: &str,
        attachment_id: &str,
        open_after: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.row(message_id, attachment_id) else {
            return;
        };
        if row.saving {
            return;
        }
        let item = row.item.clone();
        let name = shell::safe_filename(&row.name());
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let message = message_id.to_owned();
        let frame = cx.global::<Services>().runtime().spawn({
            let item = item.clone();
            async move { att::frame(&core, &account, &message, &item).await }
        });
        self.set_saving(message_id, attachment_id, true);
        cx.notify();
        let chosen = cx.prompt_for_new_path(&secure::default_directory(), Some(&name));
        let (message, attachment) = (message_id.to_owned(), attachment_id.to_owned());
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => Some(path),
                _ => None,
            };
            let outcome = match path {
                None => None,
                Some(path) => Some(match frame.await {
                    Ok(Ok(frame)) => {
                        let target = path.clone();
                        cx.background_executor()
                            .spawn(async move { shell::save_marked(&target, &frame.payload) })
                            .await
                            .map(|()| path)
                            .map_err(|err| {
                                tracing::warn!("reader: saving an attachment failed: {err}");
                                None
                            })
                    }
                    Ok(Err(err)) => Err(Some(err)),
                    Err(_) => Err(None),
                }),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_saving(&message, &attachment, false);
                cx.notify();
                match outcome {
                    None => {}
                    Some(Ok(path)) => saved(path, &name, open_after, window, cx),
                    Some(Err(Some(err))) => {
                        Toasts::push(window, cx, Toast::error(error_text(err)));
                    }
                    Some(Err(None)) => {
                        Toasts::push(
                            window,
                            cx,
                            Toast::error(m::desktop_attach_save_failed(&name)),
                        );
                    }
                }
            });
        })
        .detach();
    }
}

fn saved(path: PathBuf, name: &str, open_after: bool, window: &mut Window, cx: &mut App) {
    if open_after {
        cx.open_with_system(&path);
        return;
    }
    let shown = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_owned());
    let reveal = if cfg!(target_os = "macos") {
        m::desktop_attach_show_in_finder()
    } else {
        m::desktop_attach_show_in_folder()
    };
    let path = Arc::new(path);
    Toasts::push(
        window,
        cx,
        Toast::success(m::desktop_attach_saved(&shown)).action(reveal, move |_, cx| {
            cx.reveal_path(&path);
        }),
    );
}

fn sans(size: f32) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
}

fn mono(size: f32) -> gpui_kit::Div {
    div()
        .font_family(FONT_MONO.name)
        .text_size(px(size * FONT_MONO.size_adjust))
}

pub fn list(
    reader: &Reader,
    message_id: &str,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> Option<AnyElement> {
    let c = |t| theme.color(t);
    let listing = reader.open.as_ref()?.attachments.get(message_id)?;
    let this = cx.entity().downgrade();
    let has_invites = matches!(
        reader.open.as_ref()?.bodies.get(message_id),
        Some(BodyState::Ready(body)) if !body.invites.is_empty()
    );
    let rows = match listing {
        Listing::Ready(rows) => {
            let rows: Vec<&Row> = rows
                .iter()
                .filter(|r| {
                    !(has_invites && r.item.header.as_ref().is_some_and(|h| h.is_calendar()))
                })
                .collect();
            if rows.is_empty() {
                return None;
            }
            rows
        }
        Listing::Loading => {
            return Some(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(skeleton_card(message_id, theme))
                    .into_any_element(),
            );
        }
        Listing::Failed => {
            let target = message_id.to_owned();
            return Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        sans(12.5)
                            .text_color(c(ColorToken::Danger700))
                            .child(m::mail_attach_err_network()),
                    )
                    .child(
                        Button::new(eid("reader-att-list-retry", message_id))
                            .ghost()
                            .size(Size::Sm)
                            .icon(IconName::RotateRight)
                            .label(m::common_retry())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |r, cx| {
                                    r.retry_attachment(&target, None, window, cx)
                                })
                                .ok();
                            }),
                    )
                    .into_any_element(),
            );
        }
    };
    let heading = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_color(c(ColorToken::FgMuted))
        .child(
            Icon::hidden(IconName::Paperclip)
                .size(14.0)
                .color(c(ColorToken::FgMuted)),
        )
        .child(sans(12.5).child(m::mail_attach_count(rows.len() as u64)));
    let cards = rows
        .iter()
        .map(|row| card(row, message_id, theme, window, cx))
        .collect::<Vec<_>>();
    Some(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(heading)
            .child(div().flex().flex_wrap().gap(px(8.0)).children(cards))
            .into_any_element(),
    )
}

fn skeleton_card(message_id: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .w(px(CARD_WIDTH))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(theme.color(ColorToken::Border))
        .child(
            Skeleton::new(eid("reader-att-skel-icon", message_id))
                .w(px(32.0))
                .h(32.0)
                .radius(RADIUS_MD)
                .theme(theme),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    Skeleton::new(eid("reader-att-skel-name", message_id))
                        .w(px(124.0))
                        .h(11.0)
                        .theme(theme),
                )
                .child(
                    Skeleton::new(eid("reader-att-skel-size", message_id))
                        .w(px(52.0))
                        .h(9.0)
                        .theme(theme),
                ),
        )
}

fn card(
    row: &Row,
    message_id: &str,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let c = |t| theme.color(t);
    let key = format!("{message_id}-{}", row.item.id);
    let group: SharedString = format!("reader-att-{key}").into();
    let this = cx.entity().downgrade();
    let name = row.name();
    let file_kind = kind::file_kind(&name);
    let (icon_bg, icon_fg) = kind_colors(file_kind, &theme);
    let ready = row.state == RowState::Ready;
    let previewable = row.previewable();
    let preview_focus = keyed_focus(eid("reader-att-focus", &key), window, cx);
    let icon = if ready {
        kind_icon(file_kind)
    } else {
        IconName::Paperclip
    };
    let text = match row.state {
        RowState::Loading => div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                Skeleton::new(eid("reader-att-name-skel", &key))
                    .w(px(124.0))
                    .h(11.0)
                    .theme(theme),
            )
            .child(
                Skeleton::new(eid("reader-att-size-skel", &key))
                    .w(px(52.0))
                    .h(9.0)
                    .theme(theme),
            ),
        RowState::Error(err) => div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .min_w_0()
            .child(
                sans(13.0)
                    .text_color(c(ColorToken::Danger700))
                    .child(Text::new("error".into(), error_text(err).into())),
            )
            .child(
                mono(11.0)
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new("size".into(), size_text(row.item.size()).into())),
            ),
        RowState::Ready => div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .min_w_0()
            .child(
                sans(13.0)
                    .id(eid("reader-att-name", &key))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(c(ColorToken::FgStrong))
                    .when(previewable, |el| {
                        let (this, message, id) =
                            (this.clone(), message_id.to_owned(), row.item.id.clone());
                        el.role(Role::Link)
                            .aria_label(name.clone())
                            .aria_description(m::mail_preview_open())
                            .track_focus(&preview_focus.clone().tab_index(0))
                            .key_ring(RADIUS_XS, &theme)
                            .group_hover(group.clone(), |s| {
                                s.text_color(c(ColorToken::Pine700)).underline()
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                this.update(cx, |r, cx| r.open_viewer(&message, &id, window, cx))
                                    .ok();
                            })
                    })
                    .when(previewable, |el| el.child(name.clone()))
                    .when(!previewable, |el| {
                        el.child(Text::new("name".into(), name.clone().into()))
                    }),
            )
            .child(
                mono(11.0)
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new("size".into(), size_text(row.item.size()).into())),
            ),
    };
    let actions = match row.state {
        RowState::Error(_) => div().flex().child({
            let (this, message, id) = (this.clone(), message_id.to_owned(), row.item.id.clone());
            Button::new(eid("reader-att-retry", &key))
                .ghost()
                .size(Size::IconSm)
                .icon(IconName::RotateRight)
                .tooltip(m::common_retry())
                .accessibility_label(m::common_retry())
                .theme(theme)
                .on_click(move |_, window, cx| {
                    this.update(cx, |r, cx| {
                        r.retry_attachment(&message, Some(&id), window, cx)
                    })
                    .ok();
                })
        }),
        _ => div()
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .opacity(0.0)
                    .group_hover(group.clone(), |s| s.opacity(1.0))
                    .child(action_button(
                        eid("reader-att-open", &key),
                        IconName::ArrowUpRightFromSquare,
                        m::common_open(),
                        ready && !row.saving,
                        (
                            this.clone(),
                            message_id.to_owned(),
                            row.item.id.clone(),
                            true,
                        ),
                        theme,
                    )),
            )
            .child(
                action_button(
                    eid("reader-att-download", &key),
                    IconName::Download,
                    if row.saving {
                        m::mail_attach_downloading()
                    } else {
                        m::mail_attach_download()
                    },
                    ready && !row.saving,
                    (
                        this.clone(),
                        message_id.to_owned(),
                        row.item.id.clone(),
                        false,
                    ),
                    theme,
                )
                .busy(row.saving),
            ),
    };
    let surface = if matches!(row.state, RowState::Error(_)) {
        c(ColorToken::Danger100)
    } else {
        c(ColorToken::BgRaised)
    };
    div()
        .id(eid("reader-att", &key))
        .role(Role::Group)
        .aria_label(name.clone())
        .group(group)
        .flex()
        .items_center()
        .gap(px(10.0))
        .w(px(CARD_WIDTH))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(RADIUS_MD))
        .border_1()
        .border_color(c(ColorToken::Border))
        .bg(surface)
        .hover(|s| {
            s.bg(c(ColorToken::Surface))
                .border_color(c(ColorToken::BorderStrong))
        })
        .when(previewable, |el| {
            let (this, message, id) = (this.clone(), message_id.to_owned(), row.item.id.clone());
            el.cursor_pointer()
                .tip(
                    Tip::new(eid("reader-att-tip", &key), m::mail_preview_open()).theme(theme),
                    None,
                    window,
                    cx,
                )
                .on_click(move |_, window, cx| {
                    this.update(cx, |r, cx| r.open_viewer(&message, &id, window, cx))
                        .ok();
                })
        })
        .child(
            div()
                .flex_none()
                .size(px(32.0))
                .rounded(px(RADIUS_MD))
                .flex()
                .items_center()
                .justify_center()
                .bg(icon_bg)
                .child(Icon::hidden(icon).size(17.0).color(icon_fg)),
        )
        .child(div().flex_1().min_w_0().child(text))
        .child(div().flex_none().child(actions))
        .into_any_element()
}

type Target = (gpui_kit::WeakEntity<Reader>, String, String, bool);

fn action_button(
    id: ElementId,
    icon: IconName,
    label: &'static str,
    enabled: bool,
    (this, message, attachment, open_after): Target,
    theme: Theme,
) -> Button {
    Button::new(id)
        .ghost()
        .size(Size::IconSm)
        .icon(icon)
        .tooltip(label)
        .accessibility_label(label)
        .disabled(!enabled)
        .theme(theme)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            this.update(cx, |r, cx| {
                r.save_attachment(&message, &attachment, open_after, window, cx)
            })
            .ok();
        })
}
