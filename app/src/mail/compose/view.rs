use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, ElementId, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, relative,
};
use thelemail_core::compose::identities::IdentityKind;
use thelemail_core::compose::reply::{mode_name, parse_mode};
use thelemail_core::compose::reply_recipients::ReplyMode;
use thelemail_core::drafts::doc::{DraftLoad, DraftSaveStatus};
use thelemail_core::send::block::{attachment_status_text, has_failed_attachment};
use thelemail_core::send::view::{InlineAction, SendErrorView, send_error_view};
use thelemail_core::trust::enc::EncTone;
use thelemail_i18n::m;
use thelemail_ui::a11y::KeyRingExt as _;
use thelemail_ui::avatar::{Avatar, initials, palette_slot};
use thelemail_ui::button::{Button, Size, SplitButton, Variant};
use thelemail_ui::choice::{SegmentOption, Segmented};
use thelemail_ui::drop::drop_overlay;
use thelemail_ui::editor::{EditorToolbar, SignatureToggle};
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{
    Align, ConfirmDialog, DropdownMenu, MenuItem, Placement, Popover, overlay_cover,
};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{
    ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL, RADIUS_CONTROL_COMPACT, RADIUS_PILL,
    RADIUS_SURFACE, RADIUS_XS,
};

use super::session::{Compose, ComposeEvent, Field};
use super::{CloseCompose, SendMessage};
use crate::mail::send::{InlineSendError, SendGuardDialog, SendingVeil};
use crate::mail::trust::{DirectoryFailDialog, TofuDialog};

pub const DROP_GROUP: &str = "compose-drop";
const LABEL_W: f32 = 50.0;
const ROW_PAD: f32 = 16.0;
const ROW_MIN: f32 = 42.0;
const INLINE_BODY_MIN: f32 = 170.0;
const INLINE_BODY_MAX: f32 = 420.0;
const FROM_FILTER_AT: usize = 7;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct InlineChrome {
    pub expanded: bool,
    pub pane: bool,
    pub pane_toggle: bool,
    pub presence: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Float,
    Expanded,
}

fn glyph(name: IconName, size: gpui_kit::Pixels, color: gpui_kit::Hsla) -> Icon {
    Icon::hidden(name)
        .size(thelemail_ui::zoom::unzoom(size))
        .color(color)
}

fn label(text: impl Into<SharedString>, theme: Theme) -> gpui_kit::Div {
    div()
        .flex_none()
        .w(px(LABEL_W))
        .font_family(FONT_SANS.name)
        .text_size(px(13.0))
        .text_color(theme.color(ColorToken::FgMuted))
        .child(text.into())
}

fn row(theme: Theme) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(14.0))
        .min_h(px(ROW_MIN))
        .px(px(ROW_PAD))
        .py(px(6.0))
        .border_b_1()
        .border_color(theme.color(ColorToken::BorderSoft))
}

fn banner(theme: Theme, tone: ColorToken, text: impl Into<SharedString>) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .mx(px(ROW_PAD))
        .my(px(6.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(ColorToken::Warning100))
        .text_color(theme.color(tone))
        .font_family(FONT_SANS.name)
        .text_size(px(13.0))
        .child(glyph(
            IconName::CircleExclamation,
            px(14.0),
            theme.color(tone),
        ))
        .child(div().flex_1().min_w_0().child(text.into()))
}

impl Compose {
    fn listen(
        &self,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut gpui_kit::App) + 'static {
        let this = cx.entity().downgrade();
        let f = Rc::new(f);
        move |window, cx| {
            let f = f.clone();
            this.update(cx, |c, cx| f(c, window, cx)).ok();
        }
    }

    fn save_line(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let status = self.save_status(cx);
        let (icon, text) = match status {
            DraftSaveStatus::Loading => (None, m::mail_compose_opening()),
            DraftSaveStatus::Saving => (None, m::mail_compose_saving()),
            DraftSaveStatus::Saved => (Some(IconName::Check), m::mail_compose_draft_saved()),
            DraftSaveStatus::Failed => (
                Some(IconName::CircleExclamation),
                m::mail_compose_not_saved(),
            ),
            DraftSaveStatus::Unsaved => (None, m::mail_compose_unsaved()),
            DraftSaveStatus::Idle | DraftSaveStatus::LoadFailed => (None, m::mail_compose_draft()),
        };
        let tracked = self.tracked(cx);
        let att_failed = has_failed_attachment(&tracked);
        let text = match attachment_status_text(&tracked) {
            Some(att) if self.load == DraftLoad::Ready => format!("{text} · {att}"),
            _ => text.to_owned(),
        };
        let icon = if att_failed {
            Some(IconName::CircleExclamation)
        } else {
            icon
        };
        let tone = if status == DraftSaveStatus::Failed {
            ColorToken::Danger700
        } else if att_failed {
            ColorToken::Warning700
        } else {
            ColorToken::FgFaint
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .font_family(FONT_SANS.name)
            .text_size(px(12.0))
            .text_color(c(tone))
            .when_some(icon, |el, icon| {
                el.child(glyph(
                    icon,
                    px(13.0),
                    c(if att_failed {
                        tone
                    } else {
                        ColorToken::FgFaint
                    }),
                ))
            })
            .child(text)
            .into_any_element()
    }

    fn header(&self, view: View, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let saved = self.save_line(theme, cx);
        let expanded = view == View::Expanded;
        let minimize = self.listen(cx, |_, _, cx| cx.emit(ComposeEvent::Minimize));
        let toggle = self.listen(cx, move |_, _, cx| cx.emit(ComposeEvent::Expand(!expanded)));
        let collapse = self.listen(cx, |_, _, cx| cx.emit(ComposeEvent::Expand(false)));
        let close = self.listen(cx, |c, window, cx| c.close_keeping_draft(window, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(46.0))
            .pl(px(ROW_PAD))
            .pr(px(8.0))
            .border_b_1()
            .border_color(c(ColorToken::BorderSoft))
            .when(expanded, |el| {
                el.child(
                    Button::new("compose-return")
                        .ghost()
                        .size(Size::Sm)
                        .icon(IconName::ArrowLeft)
                        .label(m::mail_compose_collapse())
                        .theme(theme)
                        .on_click(move |_, window, cx| collapse(window, cx)),
                )
            })
            .child(
                div()
                    .flex_none()
                    .font_family(FONT_SANS.name)
                    .text_size(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(ColorToken::FgStrong))
                    .child(if self.forward.is_some() {
                        m::mail_reader_forward()
                    } else {
                        m::mail_compose_new_message()
                    }),
            )
            .when(!self.account_email.is_empty(), |el| {
                el.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5))
                        .text_color(c(ColorToken::FgMuted))
                        .child(m::mail_compose_in_account(&self.account_email)),
                )
            })
            .child(saved)
            .child(div().flex_1())
            .child(
                Button::new("compose-minimize")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Minus)
                    .tooltip(m::mail_compose_minimize())
                    .theme(theme)
                    .on_click(move |_, window, cx| minimize(window, cx)),
            )
            .child(
                Button::new("compose-size")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(if expanded {
                        IconName::DownLeftAndUpRightToCenter
                    } else {
                        IconName::UpRightAndDownLeftFromCenter
                    })
                    .pressed(expanded)
                    .tooltip(if expanded {
                        m::mail_compose_collapse()
                    } else {
                        m::mail_compose_expand()
                    })
                    .theme(theme)
                    .on_click(move |_, window, cx| toggle(window, cx)),
            )
            .child(
                Button::new("compose-close")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Xmark)
                    .busy(self.closing)
                    .tooltip(m::common_close())
                    .theme(theme)
                    .on_click(move |_, window, cx| close(window, cx)),
            )
            .into_any_element()
    }

    fn sender_row(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = move |t| theme.color(t);
        let revoked = self.revoked(cx);
        let ident = self.ident(cx);
        let (name, email) = match &revoked {
            Some((email, name)) => (name.clone(), email.clone()),
            None => (ident.name.clone(), ident.email.clone()),
        };
        let from_label = SharedString::from(m::mail_compose_send_from_account(&self.account_email));
        let face = Avatar::new(
            "compose-from-face",
            initials(Some(&name), Some(&email)),
            if revoked.is_some() {
                4
            } else {
                palette_slot(&email.to_lowercase())
            },
        )
        .size(22.0)
        .theme(theme);
        let open = self.from_open;
        let gone = revoked.is_some();
        let this = cx.entity().downgrade();
        let trigger_keys = this.clone();
        let menu = self.sender_menu(theme, cx);
        let picker = Popover::new("compose-from")
            .open(open, move |want, window, cx| {
                this.update(cx, |c, cx| {
                    c.from_open = want;
                    c.from_cursor = None;
                    if want && c.options(cx).len() >= FROM_FILTER_AT {
                        c.from_query.update(cx, |q, cx| q.focus(window, cx));
                    }
                    cx.notify();
                })
                .ok();
            })
            .placement(Placement::Bottom)
            .align(Align::Start)
            .width(340.0)
            .label(from_label.clone())
            .theme(theme)
            .trigger(move |open, toggle, focus| {
                div()
                    .id("compose-from-trigger")
                    .role(Role::Button)
                    .aria_label(from_label.clone())
                    .aria_expanded(open)
                    .track_focus(&focus)
                    .key_ring(RADIUS_CONTROL, &theme)
                    .on_key_down(move |event, window, cx| {
                        trigger_keys
                            .update(cx, |c, cx| c.trigger_key(event, window, cx))
                            .ok();
                    })
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(RADIUS_CONTROL))
                    .cursor_pointer()
                    .when(open, |el| el.bg(c(ColorToken::GhostHover)))
                    .hover(|s| s.bg(c(ColorToken::GhostHover)))
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .child(face)
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(FONT_SANS.name)
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(if gone {
                                ColorToken::Danger700
                            } else {
                                ColorToken::FgStrong
                            }))
                            .when(gone, |el| el.line_through())
                            .child(name),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.0 * FONT_MONO.size_adjust))
                            .text_color(c(if gone {
                                ColorToken::Danger700
                            } else {
                                ColorToken::FgMuted
                            }))
                            .when(gone, |el| el.line_through())
                            .child(format!("<{email}>")),
                    )
                    .child(glyph(
                        IconName::ChevronDown,
                        px(14.0),
                        c(ColorToken::FgMuted),
                    ))
            })
            .content(move |_| menu);
        let choose = self.listen(cx, |c, _, cx| {
            c.from_open = true;
            cx.notify();
        });
        let note = match &revoked {
            Some((email, _)) => Some(
                banner(
                    theme,
                    ColorToken::Danger700,
                    m::mail_compose_from_revoked(email),
                )
                .child(
                    Button::new("compose-choose-from")
                        .size(Size::Sm)
                        .label(m::mail_compose_choose_address())
                        .theme(theme)
                        .on_click(move |_, window, cx| choose(window, cx)),
                ),
            ),
            None if self.no_sender(cx) => Some(banner(
                theme,
                ColorToken::FgMuted,
                m::mail_compose_no_sender(),
            )),
            None => None,
        };
        div()
            .flex()
            .flex_col()
            .child(
                row(theme)
                    .child(label(m::mail_compose_from(), theme))
                    .child(div().flex_1().min_w_0().flex().child(picker)),
            )
            .children(note)
            .into_any_element()
    }

    fn sender_menu(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let options = self.options(cx);
        let filterable = options.len() >= FROM_FILTER_AT;
        let shown = self.sender_shown(cx);
        let revoked = self.revoked(cx);
        let selected = if revoked.is_some() {
            None
        } else {
            Some(self.ident(cx).email)
        };
        let querying = !self.from_query.read(cx).value().trim().is_empty();
        let cursor = self.from_cursor;
        let kind = |k: IdentityKind| match k {
            IdentityKind::Alias => m::mail_compose_ident_shared(),
            IdentityKind::Identity => m::mail_compose_ident_identity(),
            IdentityKind::Default => m::mail_compose_ident_default(),
        };
        let item = |id: ElementId,
                    name: String,
                    email: String,
                    tag: &'static str,
                    on: bool,
                    gone: bool,
                    active: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(11.0))
                .w_full()
                .px(px(9.0))
                .py(px(8.0))
                .rounded(px(RADIUS_CONTROL_COMPACT))
                .when(on, |el| el.bg(c(ColorToken::Pine100)))
                .when(active && !on, |el| el.bg(c(ColorToken::BgSunken)))
                .when(!gone, |el| {
                    el.cursor_pointer().hover(|s| s.bg(c(ColorToken::BgSunken)))
                })
                .child(
                    Avatar::new(
                        ElementId::Name(format!("from-av-{email}").into()),
                        initials(Some(&name), Some(&email)),
                        if gone {
                            4
                        } else {
                            palette_slot(&email.to_lowercase())
                        },
                    )
                    .size(30.0)
                    .theme(theme),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .font_family(FONT_SANS.name)
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(if gone {
                                            ColorToken::FgFaint
                                        } else {
                                            ColorToken::Fg
                                        }))
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .px(px(7.0))
                                        .py(px(1.0))
                                        .rounded(px(RADIUS_PILL))
                                        .bg(c(if gone {
                                            ColorToken::Danger100
                                        } else {
                                            ColorToken::Brass100
                                        }))
                                        .text_color(c(if gone {
                                            ColorToken::Danger700
                                        } else {
                                            ColorToken::Brass700
                                        }))
                                        .font_family(FONT_SANS.name)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(tag.to_uppercase()),
                                ),
                        )
                        .child(
                            div()
                                .font_family(FONT_MONO.name)
                                .text_size(px(12.0 * FONT_MONO.size_adjust))
                                .text_color(c(if gone {
                                    ColorToken::FgFaint
                                } else {
                                    ColorToken::Fg
                                }))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .child(email.clone()),
                        ),
                )
                .when(on, |el| {
                    el.child(glyph(IconName::Check, px(17.0), c(ColorToken::Pine700)))
                })
        };
        let mut list: Vec<AnyElement> = Vec::new();
        if let Some((email, name)) = revoked.filter(|_| !querying) {
            list.push(
                item(
                    "from-gone".into(),
                    name,
                    email,
                    m::mail_compose_from_gone(),
                    false,
                    true,
                    false,
                )
                .into_any_element(),
            );
        }
        for (i, o) in shown.iter().enumerate() {
            let on = selected.as_deref() == Some(o.email.as_str());
            let pick = o.email.clone();
            let choose = self.listen(cx, move |c, window, cx| c.pick_from(&pick, window, cx));
            list.push(
                item(
                    ElementId::Name(format!("from-{}", o.email).into()),
                    o.name.clone(),
                    o.email.clone(),
                    kind(o.kind),
                    on,
                    false,
                    cursor == Some(i),
                )
                .on_click(move |_, window, cx| choose(window, cx))
                .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(9.0))
                    .pt(px(7.0))
                    .pb(px(8.0))
                    .mb(px(4.0))
                    .border_b_1()
                    .border_color(c(ColorToken::BorderSoft))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(ColorToken::FgMuted))
                    .child(m::mail_compose_send_from_account(&self.account_email)),
            )
            .when(filterable, |el| {
                el.child(
                    div().px(px(2.0)).pb(px(6.0)).child(
                        thelemail_ui::field::SearchField::new(
                            "compose-from-filter",
                            &self.from_query,
                        )
                        .size(FieldSize::Sm)
                        .label(m::mail_compose_from_filter())
                        .theme(theme),
                    ),
                )
            })
            .children(list)
            .when(shown.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(9.0))
                        .py(px(8.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(13.0))
                        .text_color(c(ColorToken::FgMuted))
                        .child(m::mail_compose_from_no_match()),
                )
            })
            .child(
                div()
                    .mt(px(4.0))
                    .px(px(9.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .border_t_1()
                    .border_color(c(ColorToken::BorderSoft))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.0))
                    .text_color(c(ColorToken::FgMuted))
                    .child(m::mail_compose_from_account_only()),
            )
            .into_any_element()
    }

    fn recipient_row(&self, field: Field, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let text = match field {
            Field::To => m::mail_recip_to(),
            Field::Cc => m::mail_recip_cc(),
            Field::Bcc => m::mail_recip_bcc(),
        };
        let right: Option<AnyElement> = match field {
            Field::To => {
                let toggles: Vec<_> = [(Field::Cc, self.show_cc), (Field::Bcc, self.show_bcc)]
                    .into_iter()
                    .filter(|(_, shown)| !shown)
                    .map(|(f, _)| {
                        let show =
                            self.listen(cx, move |c, window, cx| c.show_field(f, window, cx));
                        Button::new(match f {
                            Field::Cc => "compose-show-cc",
                            _ => "compose-show-bcc",
                        })
                        .ghost()
                        .size(Size::Sm)
                        .label(match f {
                            Field::Cc => m::mail_recip_cc(),
                            _ => m::mail_recip_bcc(),
                        })
                        .theme(theme)
                        .on_click(move |_, window, cx| show(window, cx))
                    })
                    .collect();
                Some(
                    div()
                        .flex()
                        .gap(px(2.0))
                        .children(toggles)
                        .into_any_element(),
                )
            }
            _ => {
                let hide = self.listen(cx, move |c, _, cx| c.hide_field(field, cx));
                Some(
                    Button::new(match field {
                        Field::Cc => "compose-hide-cc",
                        _ => "compose-hide-bcc",
                    })
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Xmark)
                    .tooltip(m::mail_recip_remove_field(text))
                    .theme(theme)
                    .on_click(move |_, window, cx| hide(window, cx))
                    .into_any_element(),
                )
            }
        };
        row(theme)
            .items_start()
            .child(
                label(text, theme)
                    .pt(px(5.0))
                    .text_color(c(ColorToken::FgMuted)),
            )
            .child(div().flex_1().min_w_0().child(self.input(field).clone()))
            .children(right.map(|r| div().flex_none().child(r)))
            .into_any_element()
    }

    fn enc_row(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let summary = self.summary();
        let (icon, tone) = match summary.tone {
            EncTone::None => (IconName::Envelope, ColorToken::FgMuted),
            EncTone::Partial => (IconName::Envelope, ColorToken::Warning700),
            EncTone::Unknown => (IconName::CircleExclamation, ColorToken::Warning700),
            EncTone::Pending => (IconName::Lock, ColorToken::FgMuted),
            EncTone::Ok => (IconName::Lock, ColorToken::Success700),
        };
        let toggle = self.listen(cx, |c, _, cx| {
            c.enc_open = !c.enc_open;
            cx.notify();
        });
        div()
            .flex()
            .flex_col()
            .px(px(ROW_PAD))
            .py(px(8.0))
            .gap(px(4.0))
            .border_b_1()
            .border_color(c(ColorToken::BorderSoft))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(glyph(icon, px(15.0), c(tone)))
                    .child(
                        div()
                            .font_family(FONT_SANS.name)
                            .text_size(px(13.0))
                            .text_color(c(tone))
                            .child(summary.label.clone()),
                    )
                    .child(
                        div()
                            .id("compose-enc-details")
                            .role(Role::Button)
                            .aria_label(m::mail_compose_enc_details())
                            .aria_expanded(self.enc_open)
                            .track_focus(&self.enc_focus.clone().tab_index(0))
                            .key_ring(RADIUS_XS, &theme)
                            .font_family(FONT_SANS.name)
                            .text_size(px(12.5))
                            .text_color(c(ColorToken::Link))
                            .cursor_pointer()
                            .on_click(move |_, window, cx| toggle(window, cx))
                            .child(m::mail_compose_enc_details()),
                    ),
            )
            .when(self.enc_open, |el| {
                el.child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.5))
                        .line_height(relative(1.45))
                        .text_color(c(ColorToken::FgMuted))
                        .child(summary.title.clone()),
                )
            })
            .into_any_element()
    }

    fn attachments_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.attachments.read(cx).visible() {
            return None;
        }
        Some(
            div()
                .px(px(ROW_PAD))
                .py(px(8.0))
                .child(self.attachments.clone())
                .into_any_element(),
        )
    }

    fn error_parts(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        let Some(err) = self.session.error().cloned() else {
            return (None, None);
        };
        let primary = self
            .to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .find(|c| c.valid)
            .map(|c| c.email.clone())
            .unwrap_or_else(|| m::mail_compose_this_recipient().to_owned());
        let name_of = |address: &str| {
            self.to
                .iter()
                .chain(&self.cc)
                .chain(&self.bcc)
                .find(|c| c.email.eq_ignore_ascii_case(address))
                .map(|c| c.name.clone())
                .unwrap_or_default()
        };
        match send_error_view(&err, self.session.attempts(), &primary) {
            SendErrorView::Inline(inline) => {
                let act = self.listen_action(cx);
                let dismiss = self.listen(cx, |c, _, cx| c.clear_error(cx));
                (
                    Some(
                        div()
                            .px(px(ROW_PAD))
                            .py(px(6.0))
                            .child(
                                InlineSendError::new("compose-send-error", inline)
                                    .theme(theme)
                                    .on_action(move |action, window, cx| act(action, window, cx))
                                    .on_dismiss(move |window, cx| dismiss(window, cx)),
                            )
                            .into_any_element(),
                    ),
                    None,
                )
            }
            SendErrorView::Warning(text) => (
                Some(banner(theme, ColorToken::Warning700, text).into_any_element()),
                None,
            ),
            SendErrorView::KeyChange(change) => {
                let send = self.listen(cx, |c, window, cx| c.trust_and_send(window, cx));
                let cancel = self.listen(cx, |c, _, cx| c.clear_error(cx));
                (
                    None,
                    Some(
                        TofuDialog::key_change("compose-tofu", &name_of(&change.address), &change)
                            .open(true)
                            .theme(theme)
                            .on_send_anyway(move |window, cx| send(window, cx))
                            .on_cancel(move |window, cx| cancel(window, cx))
                            .into_any_element(),
                    ),
                )
            }
            SendErrorView::ExternalKeyChange(change) => {
                let send = self.listen(cx, |c, window, cx| c.accept_external_and_send(window, cx));
                let cancel = self.listen(cx, |c, _, cx| c.clear_error(cx));
                (
                    None,
                    Some(
                        TofuDialog::external("compose-tofu-external", "", &change)
                            .open(true)
                            .theme(theme)
                            .on_send_anyway(move |window, cx| send(window, cx))
                            .on_cancel(move |window, cx| cancel(window, cx))
                            .into_any_element(),
                    ),
                )
            }
            SendErrorView::Directory(fail) => {
                let edit = self.listen(cx, |c, window, cx| {
                    c.dismiss_error(cx);
                    c.focus_to(window, cx);
                });
                let retry = self.listen(cx, |c, window, cx| c.retry_send(window, cx));
                let cancel = self.listen(cx, |c, _, cx| c.clear_error(cx));
                let name = name_of(&fail.address);
                (
                    None,
                    Some(
                        DirectoryFailDialog::new("compose-dirfail", &name, fail)
                            .open(true)
                            .theme(theme)
                            .on_edit_recipient(move |window, cx| edit(window, cx))
                            .on_retry(move |window, cx| retry(window, cx))
                            .on_cancel(move |window, cx| cancel(window, cx))
                            .into_any_element(),
                    ),
                )
            }
        }
    }

    fn listen_action(
        &self,
        cx: &Context<Self>,
    ) -> impl Fn(InlineAction, &mut Window, &mut gpui_kit::App) + 'static {
        let this = cx.entity().downgrade();
        move |action, window, cx| {
            this.update(cx, |c, cx| match action {
                InlineAction::EditRecipient => {
                    c.dismiss_error(cx);
                    c.focus_to(window, cx);
                }
                InlineAction::Retry | InlineAction::Reload => c.retry_send(window, cx),
                InlineAction::Update => crate::mail::open_latest_release(),
                InlineAction::Unlock
                | InlineAction::SignIn
                | InlineAction::BackToDraft
                | InlineAction::GotIt => c.clear_error(cx),
            })
            .ok();
        }
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let can = self.can_send(cx);
        let sending = self.sending;
        let send = self.listen(cx, |c, window, cx| c.run_send(None, window, cx));
        let send_now = self.listen(cx, |c, window, cx| c.run_send(None, window, cx));
        let schedule = self.listen(cx, |c, window, cx| c.open_schedule(window, cx));
        let schedule_menu = self.listen(cx, |c, window, cx| c.open_schedule(window, cx));
        let discard = self.listen(cx, |c, _, cx| c.ask_discard(cx));
        let blocked = self.listen(cx, |c, _, cx| c.show_block(cx));
        let this = cx.entity().downgrade();
        let menu = DropdownMenu::new("compose-send-menu")
            .placement(Placement::Top)
            .align(Align::Start)
            .on_toggle(move |open, _, cx| {
                this.update(cx, |c, cx| {
                    if open && !c.can_send(cx) {
                        c.show_block(cx);
                        return;
                    }
                    c.send_menu = open;
                    cx.notify();
                })
                .ok();
            })
            .entry(
                MenuItem::new(m::mail_compose_send_now())
                    .icon(IconName::PaperPlane)
                    .on_select(move |window, cx| send_now(window, cx)),
            )
            .entry(
                MenuItem::new(m::mail_compose_schedule())
                    .icon(IconName::Clock)
                    .on_select(move |window, cx| schedule_menu(window, cx)),
            );
        let menu_button = Button::new("compose-send-options")
            .primary()
            .size(Size::Icon)
            .icon(IconName::ChevronDown)
            .tooltip(m::mail_compose_send_options())
            .locked(crate::lifecycle::grace::readonly_tip(&self.account_id, cx))
            .disabled(sending);
        let lock = crate::lifecycle::grace::readonly_tip(&self.account_id, cx);
        let main = Button::new("compose-send")
            .primary()
            .icon(IconName::PaperPlane)
            .label(m::mail_compose_send())
            .shortcut("⌘↵")
            .locked(lock.clone())
            .busy(sending)
            .busy_label(m::mail_compose_sending())
            .on_click(move |_, window, cx| {
                if can {
                    send(window, cx)
                } else {
                    blocked(window, cx)
                }
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(ROW_PAD))
            .py(px(10.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .child(
                SplitButton::new("compose-send-split", main, menu_button)
                    .dropdown(menu)
                    .theme(theme),
            )
            .child(
                Button::new("compose-schedule")
                    .variant(Variant::Neutral)
                    .icon(IconName::Clock)
                    .label(m::mail_compose_schedule())
                    .locked(lock)
                    .disabled(sending)
                    .theme(theme)
                    .on_click(move |_, window, cx| schedule(window, cx)),
            )
            .child(div().flex_1())
            .child(
                Button::new("compose-discard")
                    .variant(Variant::GhostDanger)
                    .icon(IconName::TrashCan)
                    .label(m::mail_compose_discard_draft())
                    .theme(theme)
                    .on_click(move |_, window, cx| discard(window, cx)),
            )
            .into_any_element()
    }

    pub(super) fn render_window(
        &mut self,
        view: View,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = |t| theme.color(t);
        let header = self.header(view, theme, cx);
        let failed_load = (self.load == DraftLoad::Failed).then(|| {
            let retry = self.listen(cx, |c, window, cx| c.retry_load(window, cx));
            banner(
                theme,
                ColorToken::Danger700,
                format!(
                    "{} {}",
                    m::mail_compose_open_draft_failed(),
                    m::mail_compose_draft_untouched()
                ),
            )
            .child(
                Button::new("compose-retry-load")
                    .size(Size::Sm)
                    .label(m::common_retry())
                    .theme(theme)
                    .on_click(move |_, window, cx| retry(window, cx)),
            )
        });
        let from = self.sender_row(theme, cx);
        let to = self.recipient_row(Field::To, theme, cx);
        let cc = self
            .show_cc
            .then(|| self.recipient_row(Field::Cc, theme, cx));
        let bcc = self
            .show_bcc
            .then(|| self.recipient_row(Field::Bcc, theme, cx));
        let enc = self.enc_row(theme, cx);
        let quote = self.reply_quote(theme, cx);
        let attachments = self.attachments_row(cx);
        let (inline_err, modal) = self.error_parts(theme, cx);
        let warning = self.warning(cx);
        let save_failed = (self.save_status(cx) == DraftSaveStatus::Failed).then(|| {
            let retry = self.listen(cx, |c, _, cx| c.retry_save(cx));
            banner(theme, ColorToken::Danger700, m::mail_compose_save_failed()).child(
                Button::new("compose-retry-save")
                    .size(Size::Sm)
                    .label(m::common_retry())
                    .theme(theme)
                    .on_click(move |_, window, cx| retry(window, cx)),
            )
        });
        let signature_body = self.signature_body(cx);
        let toggle = {
            let this = cx.entity().downgrade();
            Rc::new(
                move |on: bool, window: &mut Window, cx: &mut gpui_kit::App| {
                    this.update(cx, |c, cx| c.toggle_signature(on, window, cx))
                        .ok();
                },
            )
        };
        let attach = self.listen(cx, |c, window, cx| c.pick_files(window, cx));
        let toolbar = EditorToolbar::new("compose-toolbar", self.editor.clone())
            .signature(SignatureToggle {
                on: self.signature_on,
                disabled: signature_body.trim().is_empty(),
                on_toggle: toggle,
            })
            .extra(
                Button::new("compose-attach")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Paperclip)
                    .tooltip(m::mail_compose_attach_files())
                    .accessibility_label(m::mail_compose_attach_files())
                    .theme(theme)
                    .on_click(move |_, window, cx| attach(window, cx)),
            );
        let footer = self.footer(theme, cx);
        let drop = cx.entity().downgrade();
        let subject = row(theme)
            .child(label(m::mail_compose_subject(), theme))
            .child(
                div().flex_1().min_w_0().child(
                    TextField::new("compose-subject", &self.subject)
                        .bare()
                        .label(m::mail_compose_subject())
                        .theme(theme),
                ),
            );
        let scroll = ScrollArea::vertical("compose-scroll")
            .flex_1()
            .min_h_0()
            .theme(theme)
            .content(|d| d.flex().flex_col())
            .child(from)
            .child(to)
            .children(cc)
            .children(bcc)
            .child(enc)
            .child(subject)
            .child(
                div()
                    .px(px(ROW_PAD))
                    .py(px(12.0))
                    .min_h(px(if view == View::Expanded { 320.0 } else { 160.0 }))
                    .child(self.editor.clone()),
            )
            .children(quote)
            .children(attachments);
        let guards = (!self.guards.is_empty()).then(|| {
            let confirm = self.listen(cx, |c, window, cx| c.confirm_guards(window, cx));
            let cancel = self.listen(cx, |c, _, cx| c.cancel_guards(cx));
            SendGuardDialog::new("compose-guards", self.guards.clone())
                .theme(theme)
                .on_confirm(move |window, cx| confirm(window, cx))
                .on_cancel(move |window, cx| cancel(window, cx))
                .into_any_element()
        });
        let discard = self.confirm_discard.then(|| {
            let confirm = self.listen(cx, |c, _, cx| c.discard(cx));
            let close = self.listen(cx, |c, _, cx| {
                c.confirm_discard = false;
                cx.notify();
            });
            ConfirmDialog::new(
                "compose-discard-confirm",
                m::mail_compose_discard_title(),
                m::mail_compose_discard_draft(),
            )
            .open(true)
            .danger()
            .icon(IconName::TrashCan)
            .subtitle(self.title_line(cx))
            .child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(14.0))
                    .text_color(c(ColorToken::FgMuted))
                    .child(m::mail_compose_discard_body()),
            )
            .theme(theme)
            .on_confirm(move |window, cx| confirm(window, cx))
            .on_close(move |window, cx| close(window, cx))
            .into_any_element()
        });
        let _ = window;
        div()
            .id("compose-window")
            .relative()
            .group(DROP_GROUP)
            .size_full()
            .flex()
            .flex_col()
            .on_drop::<ExternalPaths>(move |paths, _, cx| {
                drop.update(cx, |c, cx| c.add_paths(paths, cx)).ok();
            })
            .child(header)
            .children(failed_load)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(scroll)
                    .when(self.sending, |el| el.child(SendingVeil::new().theme(theme)))
                    .child(drop_overlay(DROP_GROUP, m::mail_compose_drop(), theme)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_t_1()
                    .border_color(c(ColorToken::BorderSoft))
                    .child(toolbar),
            )
            .when_some(warning, |el, text| {
                el.child(banner(theme, ColorToken::Warning700, text))
            })
            .children(inline_err)
            .children(save_failed)
            .child(footer)
            .children(guards)
            .children(discard)
            .children(modal)
            .children(self.schedule.clone())
            .child(self.link.clone())
            .child(overlay_cover("compose-cover", window, cx))
            .into_any_element()
    }

    fn reply_header(
        &self,
        chrome: &InlineChrome,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = |t| theme.color(t);
        let Some(reply) = &self.reply else {
            return div().into_any_element();
        };
        let expanded = chrome.expanded;
        let pane = chrome.pane;
        let mode = reply.mode;
        let title: AnyElement = if expanded {
            let this = cx.entity().downgrade();
            Segmented::new(
                "reply-mode",
                vec![
                    SegmentOption::new("reply", m::mail_reader_reply()).icon(IconName::Reply),
                    SegmentOption::new("all", m::mail_reader_reply_all()).icon(IconName::ReplyAll),
                ],
            )
            .value(Some(mode_name(mode)))
            .label(m::mail_compose_reply_mode())
            .disabled(self.sending)
            .theme(theme)
            .on_change(move |value, _, cx| {
                if let Some(next) = parse_mode(&value) {
                    this.update(cx, |c, cx| c.set_mode(next, cx)).ok();
                }
            })
            .into_any_element()
        } else {
            div()
                .flex_none()
                .font_family(FONT_SANS.name)
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(ColorToken::FgStrong))
                .child(match mode {
                    ReplyMode::Reply => m::mail_reader_reply(),
                    ReplyMode::All => m::mail_reader_reply_all(),
                })
                .into_any_element()
        };
        let saved = self.save_line(theme, cx);
        let toggle_pane = self.listen(cx, move |_, _, cx| cx.emit(ComposeEvent::Pane(!pane)));
        let toggle_size = self.listen(cx, move |_, _, cx| cx.emit(ComposeEvent::Expand(!expanded)));
        let close = self.listen(cx, |c, window, cx| c.close_keeping_draft(window, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if expanded { 10.0 } else { 6.0 }))
            .h(px(if expanded { 54.0 } else { 46.0 }))
            .pl(px(if expanded { 20.0 } else { ROW_PAD }))
            .pr(px(if expanded { 12.0 } else { 10.0 }))
            .border_b_1()
            .border_color(c(ColorToken::Border))
            .child(title)
            .when(!self.account_email.is_empty(), |el| {
                el.child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .font_family(FONT_MONO.name)
                        .text_size(px(12.0))
                        .text_color(c(ColorToken::FgMuted))
                        .child(m::mail_compose_in_account(&self.account_email)),
                )
            })
            .child(div().flex_1())
            .child(saved)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .ml(px(4.0))
                    .when(expanded && chrome.pane_toggle, |el| {
                        el.child(
                            Button::new("reply-pane")
                                .ghost()
                                .size(Size::IconSm)
                                .icon(IconName::Sidebar)
                                .pressed(pane)
                                .tooltip(if pane {
                                    m::mail_compose_hide_conversation()
                                } else {
                                    m::mail_compose_show_conversation()
                                })
                                .theme(theme)
                                .on_click(move |_, window, cx| toggle_pane(window, cx)),
                        )
                    })
                    .child(
                        Button::new("reply-size")
                            .ghost()
                            .size(Size::IconSm)
                            .icon(if expanded {
                                IconName::DownLeftAndUpRightToCenter
                            } else {
                                IconName::UpRightAndDownLeftFromCenter
                            })
                            .pressed(expanded)
                            .tooltip(if expanded {
                                m::mail_compose_collapse()
                            } else {
                                m::mail_compose_expand()
                            })
                            .theme(theme)
                            .on_click(move |_, window, cx| toggle_size(window, cx)),
                    ),
            )
            .child(
                div()
                    .w(px(1.0))
                    .h(px(20.0))
                    .mx(px(4.0))
                    .bg(c(ColorToken::Border)),
            )
            .child(
                Button::new("reply-close")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Xmark)
                    .busy(self.closing)
                    .disabled(self.sending)
                    .tooltip(m::common_close())
                    .theme(theme)
                    .on_click(move |_, window, cx| close(window, cx)),
            )
            .into_any_element()
    }

    fn reply_notes(
        &self,
        presence: Option<String>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut notes = Vec::new();
        let note = |icon: IconName, text: String, warn: bool| {
            let tone = if warn {
                ColorToken::Warning700
            } else {
                ColorToken::FgMuted
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .mx(px(ROW_PAD))
                .my(px(6.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(theme.color(if warn {
                    ColorToken::Warning100
                } else {
                    ColorToken::BgSunken
                }))
                .text_color(theme.color(tone))
                .font_family(FONT_SANS.name)
                .text_size(px(13.0))
                .child(glyph(icon, px(14.0), theme.color(tone)))
                .child(div().flex_1().min_w_0().child(text))
        };
        if let Some(line) = presence {
            notes.push(note(IconName::Users, line, false).into_any_element());
        }
        if let Some(reply) = self.reply.as_ref().filter(|r| !r.notice.is_empty()) {
            let list = reply
                .notice
                .iter()
                .map(|p| p.address.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let offsite = reply.notice.iter().any(|p| p.offsite);
            let text = if offsite {
                let domain = reply
                    .origin
                    .seed
                    .sender
                    .address
                    .rsplit('@')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                m::mail_compose_reply_to_offsite(list, domain)
            } else {
                m::mail_compose_reply_to_note(list)
            };
            let instead = self.listen(cx, |c, _, cx| c.reply_to_sender(cx));
            notes.push(
                note(IconName::CircleExclamation, text, offsite)
                    .child(
                        Button::new("reply-to-sender")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::mail_compose_reply_to_sender_instead())
                            .theme(theme)
                            .on_click(move |_, window, cx| instead(window, cx)),
                    )
                    .into_any_element(),
            );
        }
        notes
    }

    fn reply_quote(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = |t| theme.color(t);
        let (quote, shown) = self.quote_shown()?;
        let forward = self.forward.is_some();
        let toggle = self.listen(cx, |c, _, cx| c.toggle_quote(cx));
        let remove = self.listen(cx, |c, _, cx| c.remove_quote(cx));
        Some(
            div()
                .flex()
                .flex_col()
                .px(px(ROW_PAD))
                .pb(px(8.0))
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new("reply-quote-toggle")
                                .variant(Variant::Neutral)
                                .size(Size::IconSm)
                                .icon(IconName::Ellipsis)
                                .pressed(shown)
                                .expanded(shown)
                                .tooltip(match (forward, shown) {
                                    (true, true) => m::mail_compose_hide_forwarded(),
                                    (true, false) => m::mail_compose_show_forwarded(),
                                    (false, true) => m::mail_compose_hide_quoted(),
                                    (false, false) => m::mail_compose_show_quoted(),
                                })
                                .theme(theme)
                                .on_click(move |_, window, cx| toggle(window, cx)),
                        )
                        .child(
                            div()
                                .font_family(FONT_SANS.name)
                                .text_size(px(12.5))
                                .text_color(c(ColorToken::FgMuted))
                                .child(if forward {
                                    m::mail_forwarded_chip()
                                } else {
                                    m::mail_compose_quoted_text()
                                }),
                        )
                        .child(
                            Button::new("reply-quote-remove")
                                .ghost()
                                .size(Size::IconSm)
                                .icon(IconName::Xmark)
                                .tooltip(m::mail_compose_remove_quoted())
                                .theme(theme)
                                .on_click(move |_, window, cx| remove(window, cx)),
                        ),
                )
                .when(shown, |el| {
                    el.child(
                        div()
                            .pl(px(14.0))
                            .border_l_2()
                            .border_color(c(ColorToken::BorderStrong))
                            .font_family(FONT_SANS.name)
                            .text_size(px(13.5))
                            .line_height(relative(1.5))
                            .text_color(c(ColorToken::FgMuted))
                            .whitespace_normal()
                            .child(quote.text.clone()),
                    )
                })
                .into_any_element(),
        )
    }

    fn reply_footer(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let can = self.can_send(cx);
        let sending = self.sending;
        let can_archive = self.reply.as_ref().is_some_and(|r| r.can_archive);
        let send = self.listen(cx, |c, window, cx| c.send_reply(false, window, cx));
        let send_menu = self.listen(cx, |c, window, cx| c.send_reply(false, window, cx));
        let archive = self.listen(cx, |c, window, cx| c.send_reply(true, window, cx));
        let blocked = self.listen(cx, |c, _, cx| c.show_block(cx));
        let discard = self.listen(cx, |c, _, cx| c.discard(cx));
        let lock = crate::lifecycle::grace::readonly_tip(&self.account_id, cx);
        let main = Button::new("reply-send")
            .primary()
            .size(Size::Sm)
            .icon(IconName::PaperPlane)
            .label(m::mail_compose_send())
            .shortcut("⌘↵")
            .locked(lock.clone())
            .busy(sending)
            .busy_label(m::mail_compose_sending())
            .on_click(move |_, window, cx| {
                if can {
                    send(window, cx)
                } else {
                    blocked(window, cx)
                }
            });
        let send_control: AnyElement = if can_archive {
            let this = cx.entity().downgrade();
            let menu = DropdownMenu::new("reply-send-menu")
                .placement(Placement::Top)
                .align(Align::Start)
                .on_toggle(move |open, _, cx| {
                    this.update(cx, |c, cx| {
                        if open && !c.can_send(cx) {
                            c.show_block(cx);
                            return;
                        }
                        c.send_menu = open;
                        cx.notify();
                    })
                    .ok();
                })
                .entry(
                    MenuItem::new(m::mail_compose_send())
                        .icon(IconName::PaperPlane)
                        .on_select(move |window, cx| send_menu(window, cx)),
                )
                .entry(
                    MenuItem::new(m::mail_compose_send_archive())
                        .icon(IconName::BoxArchive)
                        .on_select(move |window, cx| archive(window, cx)),
                );
            let chevron = Button::new("reply-send-options")
                .primary()
                .size(Size::IconSm)
                .icon(IconName::ChevronDown)
                .tooltip(m::mail_compose_send_options())
                .locked(lock)
                .disabled(sending);
            SplitButton::new("reply-send-split", main, chevron)
                .dropdown(menu)
                .theme(theme)
                .into_any_element()
        } else {
            main.theme(theme).into_any_element()
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .px(px(ROW_PAD))
            .pt(px(10.0))
            .pb(px(12.0))
            .child(send_control)
            .child(div().flex_1())
            .child(
                Button::new("reply-discard")
                    .variant(Variant::GhostDanger)
                    .size(Size::Sm)
                    .icon(IconName::TrashCan)
                    .label(m::mail_compose_discard_draft())
                    .theme(theme)
                    .on_click(move |_, window, cx| discard(window, cx)),
            )
            .into_any_element()
    }

    pub fn render_inline(
        &mut self,
        chrome: InlineChrome,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = |t| theme.color(t);
        let expanded = chrome.expanded;
        let header = self.reply_header(&chrome, theme, cx);
        let failed_load = (self.load == DraftLoad::Failed).then(|| {
            let retry = self.listen(cx, |c, window, cx| c.retry_load(window, cx));
            banner(
                theme,
                ColorToken::Danger700,
                format!(
                    "{} {}",
                    m::mail_compose_open_draft_failed(),
                    m::mail_compose_draft_untouched()
                ),
            )
            .child(
                Button::new("reply-retry-load")
                    .size(Size::Sm)
                    .label(m::common_retry())
                    .theme(theme)
                    .on_click(move |_, window, cx| retry(window, cx)),
            )
        });
        let from = self.sender_row(theme, cx);
        let notes = self.reply_notes(chrome.presence.clone(), theme, cx);
        let to = self.recipient_row(Field::To, theme, cx);
        let cc = self
            .show_cc
            .then(|| self.recipient_row(Field::Cc, theme, cx));
        let bcc = self
            .show_bcc
            .then(|| self.recipient_row(Field::Bcc, theme, cx));
        let enc = self.enc_row(theme, cx);
        let subject_text = self.subject_text(cx);
        let subject = row(theme)
            .child(label(m::mail_compose_subject(), theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(FONT_SANS.name)
                    .text_size(px(14.0))
                    .text_color(c(ColorToken::Fg))
                    .child(subject_text),
            );
        let grow = (!expanded).then_some((px(INLINE_BODY_MIN), px(INLINE_BODY_MAX)));
        self.editor.update(cx, |editor, cx| {
            if editor.set_auto_height(grow) {
                cx.notify();
            }
        });
        let editor = div()
            .px(px(ROW_PAD))
            .py(px(12.0))
            .when(expanded, |el| {
                el.flex()
                    .flex_col()
                    .min_h(px(320.0))
                    .flex_grow(1.0)
                    .child(div().flex_1().min_h_0().child(self.editor.clone()))
            })
            .when(!expanded, |el| el.child(self.editor.clone()));
        let quote = self.reply_quote(theme, cx);
        let attachments = self.attachments_row(cx);
        let signature_body = self.signature_body(cx);
        let toggle = {
            let this = cx.entity().downgrade();
            Rc::new(
                move |on: bool, window: &mut Window, cx: &mut gpui_kit::App| {
                    this.update(cx, |c, cx| c.toggle_signature(on, window, cx))
                        .ok();
                },
            )
        };
        let attach = self.listen(cx, |c, window, cx| c.pick_files(window, cx));
        let toolbar = EditorToolbar::new("reply-toolbar", self.editor.clone())
            .signature(SignatureToggle {
                on: self.signature_on,
                disabled: signature_body.trim().is_empty(),
                on_toggle: toggle,
            })
            .extra(
                Button::new("reply-attach")
                    .ghost()
                    .size(Size::IconSm)
                    .icon(IconName::Paperclip)
                    .tooltip(m::mail_compose_attach_files())
                    .accessibility_label(m::mail_compose_attach_files())
                    .theme(theme)
                    .on_click(move |_, window, cx| attach(window, cx)),
            );
        let (inline_err, modal) = self.error_parts(theme, cx);
        let warning = self.warning(cx);
        let save_failed = (self.save_status(cx) == DraftSaveStatus::Failed).then(|| {
            let retry = self.listen(cx, |c, _, cx| c.retry_save(cx));
            banner(theme, ColorToken::Danger700, m::mail_compose_save_failed()).child(
                Button::new("reply-retry-save")
                    .size(Size::Sm)
                    .label(m::common_retry())
                    .theme(theme)
                    .on_click(move |_, window, cx| retry(window, cx)),
            )
        });
        let guards = (!self.guards.is_empty()).then(|| {
            let confirm = self.listen(cx, |c, window, cx| c.confirm_guards(window, cx));
            let cancel = self.listen(cx, |c, _, cx| c.cancel_guards(cx));
            SendGuardDialog::new("reply-guards", self.guards.clone())
                .theme(theme)
                .on_confirm(move |window, cx| confirm(window, cx))
                .on_cancel(move |window, cx| cancel(window, cx))
                .into_any_element()
        });
        let footer = self.reply_footer(theme, cx);
        let middle = div()
            .flex()
            .flex_col()
            .child(from)
            .children(notes)
            .child(to)
            .children(cc)
            .children(bcc)
            .child(enc)
            .child(subject)
            .child(editor)
            .children(quote)
            .children(attachments);
        let middle: AnyElement = if expanded {
            ScrollArea::vertical("reply-scroll")
                .flex_1()
                .min_h_0()
                .theme(theme)
                .content(|d| d.flex().flex_col().min_h_full())
                .child(middle.flex_grow(1.0))
                .into_any_element()
        } else {
            middle.into_any_element()
        };
        let drop = cx.entity().downgrade();
        let send = cx.entity().downgrade();
        let escape = cx.entity().downgrade();
        let keys = cx.entity().downgrade();
        let _ = window;
        div()
            .id("reply-box")
            .key_context("Compose")
            .track_focus(&self.focus)
            .on_action(move |_: &SendMessage, window, cx| {
                send.update(cx, |c, cx| c.send_reply(false, window, cx))
                    .ok();
            })
            .on_action(move |_: &CloseCompose, _, cx| {
                escape
                    .update(cx, |c, cx| {
                        if c.from_open || c.send_menu {
                            c.from_open = false;
                            c.send_menu = false;
                            cx.notify();
                        } else {
                            cx.propagate();
                        }
                    })
                    .ok();
            })
            .on_key_down(move |event, window, cx| {
                keys.update(cx, |c, cx| c.sender_key(event, window, cx))
                    .ok();
            })
            .relative()
            .group(DROP_GROUP)
            .flex()
            .flex_col()
            .when(expanded, |el| el.size_full().bg(c(ColorToken::Bg)))
            .when(!expanded, |el| {
                el.mt(px(28.0))
                    .border_1()
                    .border_color(c(ColorToken::BorderStrong))
                    .rounded(px(RADIUS_SURFACE))
                    .bg(c(ColorToken::Surface))
                    .overflow_hidden()
            })
            .on_drop::<ExternalPaths>(move |paths, _, cx| {
                drop.update(cx, |c, cx| c.add_paths(paths, cx)).ok();
            })
            .child(header)
            .children(failed_load)
            .child(middle)
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_t_1()
                    .border_color(c(ColorToken::BorderSoft))
                    .child(toolbar),
            )
            .when_some(warning, |el, text| {
                el.child(banner(theme, ColorToken::Warning700, text))
            })
            .children(inline_err)
            .children(save_failed)
            .child(footer)
            .when(self.sending, |el| el.child(SendingVeil::new().theme(theme)))
            .child(drop_overlay(DROP_GROUP, m::mail_compose_drop(), theme))
            .children(guards)
            .children(modal)
            .child(self.link.clone())
            .into_any_element()
    }

    pub(super) fn render_dock(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = |t| theme.color(t);
        let attention = self.attention(cx);
        let open = self.listen(cx, |_, _, cx| cx.emit(ComposeEvent::Focus));
        let open_button = self.listen(cx, |_, _, cx| cx.emit(ComposeEvent::Focus));
        let close = self.listen(cx, |c, window, cx| c.close_keeping_draft(window, cx));
        div()
            .id("compose-dock")
            .flex()
            .items_center()
            .gap(px(8.0))
            .h_full()
            .px(px(12.0))
            .cursor_pointer()
            .on_click(move |_, window, cx| open(window, cx))
            .child(glyph(IconName::PenLine, px(15.0), c(ColorToken::FgMuted)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(FONT_SANS.name)
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(ColorToken::FgStrong))
                    .child(self.title_line(cx)),
            )
            .when_some(attention, |el, flag| {
                el.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.0))
                        .font_family(FONT_SANS.name)
                        .text_size(px(12.0))
                        .text_color(c(ColorToken::Danger700))
                        .child(glyph(
                            IconName::CircleExclamation,
                            px(13.0),
                            c(ColorToken::Danger700),
                        ))
                        .child(flag),
                )
            })
            .child(
                Button::new("compose-dock-open")
                    .ghost()
                    .size(Size::IconXs)
                    .icon(IconName::ChevronUp)
                    .tooltip(m::mail_compose_open())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        open_button(window, cx)
                    }),
            )
            .child(
                Button::new("compose-dock-close")
                    .ghost()
                    .size(Size::IconXs)
                    .icon(IconName::Xmark)
                    .busy(self.closing)
                    .tooltip(m::common_close())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        close(window, cx)
                    }),
            )
            .into_any_element()
    }
}
