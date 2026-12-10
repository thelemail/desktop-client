use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use std::rc::Rc;

use crate::choice::roving;
use thelemail_editor::{ListKind, MarkKind};
use thelemail_i18n::m;

use super::view::RichEditor;
use crate::button::{Button, Size};
use crate::icons::IconName;
use crate::theme::ActiveTokens as _;
use crate::tokens::ColorToken;

type ToggleHandler = std::rc::Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub struct SignatureToggle {
    pub on: bool,
    pub disabled: bool,
    pub on_toggle: ToggleHandler,
}

#[derive(IntoElement)]
pub struct EditorToolbar {
    id: ElementId,
    editor: Entity<RichEditor>,
    signature: Option<SignatureToggle>,
    extra: Option<AnyElement>,
    inline_only: bool,
}

fn keys(key: &str, shift: bool) -> SharedString {
    if cfg!(target_os = "macos") {
        format!("{}⌘{key}", if shift { "⇧" } else { "" }).into()
    } else {
        format!("Ctrl+{}{key}", if shift { "Shift+" } else { "" }).into()
    }
}

impl EditorToolbar {
    pub fn new(id: impl Into<ElementId>, editor: Entity<RichEditor>) -> Self {
        Self {
            id: id.into(),
            editor,
            signature: None,
            extra: None,
            inline_only: false,
        }
    }

    pub fn signature(mut self, signature: SignatureToggle) -> Self {
        self.signature = Some(signature);
        self
    }

    pub fn inline_only(mut self) -> Self {
        self.inline_only = true;
        self
    }

    pub fn extra(mut self, extra: impl IntoElement) -> Self {
        self.extra = Some(extra.into_any_element());
        self
    }

    fn child_id(&self, name: &'static str) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }

    fn button(
        &self,
        roving: &Roving,
        name: &'static str,
        (icon, active_icon): (IconName, IconName),
        pressed: bool,
        (tooltip, shortcut): (&'static str, Option<SharedString>),
        run: impl Fn(&mut RichEditor, &mut gpui_kit::Context<RichEditor>) + 'static,
    ) -> Button {
        let editor = self.editor.clone();
        let (focus, stop) = roving.slot(name);
        Button::new(self.child_id(name))
            .ghost()
            .size(Size::IconSm)
            .track_focus(&focus)
            .tab_stop(stop)
            .icon(icon)
            .active_icon(active_icon)
            .pressed(pressed)
            .tooltip(tooltip)
            .when_some(shortcut, Button::shortcut)
            .on_click(move |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.focus(window, cx);
                    run(editor, cx);
                });
            })
    }
}

struct Roving {
    order: Vec<&'static str>,
    handles: Vec<FocusHandle>,
    stop: usize,
}

impl Roving {
    fn slot(&self, name: &str) -> (FocusHandle, bool) {
        let ix = self.order.iter().position(|n| *n == name).unwrap_or(0);
        (self.handles[ix].clone(), ix == self.stop)
    }
}

fn separator(cx: &App) -> impl IntoElement {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(18.))
        .mx(px(6.))
        .bg(cx.tokens().color(ColorToken::BorderStrong))
}

impl RenderOnce for EditorToolbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let active = self.editor.read(cx).editor().active();
        let mut order = vec!["bold", "italic"];
        if !self.inline_only {
            order.extend(["underline", "bulleted", "numbered"]);
        }
        order.push("link");
        if !self.inline_only {
            order.push("quote");
        }
        if self.signature.is_some() {
            order.push("signature");
        }
        let handles = roving::handles(&self.id, order.len(), window, cx);
        let stop_state = window.use_keyed_state(self.child_id("stop"), cx, |_, _| 0usize);
        let stop = (*stop_state.read(cx)).min(order.len() - 1);
        let enabled = vec![true; order.len()];
        let keys_nav = roving::on_key(
            handles.clone(),
            enabled,
            true,
            Rc::new(move |ix, _, cx| stop_state.update(cx, |s, _| *s = ix)),
        );
        let roving = Roving {
            order,
            handles,
            stop,
        };
        let mark = |kind: MarkKind| {
            move |editor: &mut RichEditor, cx: &mut gpui_kit::Context<RichEditor>| {
                editor.edit(cx, |e| e.toggle_mark(kind))
            }
        };
        let list = |kind: ListKind| {
            move |editor: &mut RichEditor, cx: &mut gpui_kit::Context<RichEditor>| {
                editor.edit(cx, |e| {
                    e.toggle_list(kind);
                })
            }
        };
        let tokens = *cx.tokens();
        let signature = self.signature.as_ref().map(|signature| {
            let on = signature.on;
            let toggle = signature.on_toggle.clone();
            let (focus, stop) = roving.slot("signature");
            Button::new(self.child_id("signature"))
                .ghost()
                .size(Size::IconSm)
                .track_focus(&focus)
                .tab_stop(stop)
                .icon(IconName::PenLine)
                .active_icon(IconName::PenLineSolid)
                .pressed(on)
                .disabled(signature.disabled)
                .tooltip(if on {
                    m::mail_toolbar_remove_signature()
                } else {
                    m::mail_toolbar_add_signature()
                })
                .on_click(move |_, window, cx| toggle(!on, window, cx))
        });
        div()
            .id(self.id.clone())
            .role(Role::Toolbar)
            .aria_label(m::mail_toolbar_aria())
            .on_key_down(keys_nav)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(1.))
            .px(px(13.))
            .py(px(6.))
            .border_t_1()
            .border_color(tokens.color(ColorToken::Border))
            .bg(tokens.color(ColorToken::BgRaised))
            .child(self.button(
                &roving,
                "bold",
                (IconName::Bold, IconName::BoldSolid),
                active.bold,
                (m::mail_toolbar_bold(), Some(keys("B", false))),
                mark(MarkKind::Bold),
            ))
            .child(self.button(
                &roving,
                "italic",
                (IconName::Italic, IconName::ItalicSolid),
                active.italic,
                (m::mail_toolbar_italic(), Some(keys("I", false))),
                mark(MarkKind::Italic),
            ))
            .when(!self.inline_only, |row| {
                row.child(self.button(
                    &roving,
                    "underline",
                    (IconName::Underline, IconName::UnderlineSolid),
                    active.underline,
                    (m::mail_toolbar_underline(), Some(keys("U", false))),
                    mark(MarkKind::Underline),
                ))
                .child(separator(cx))
                .child(self.button(
                    &roving,
                    "bulleted",
                    (IconName::ListUl, IconName::ListUlSolid),
                    active.bullet_list,
                    (m::mail_toolbar_bulleted(), Some(keys("8", true))),
                    list(ListKind::Bullet),
                ))
                .child(self.button(
                    &roving,
                    "numbered",
                    (IconName::ListOl, IconName::ListOlSolid),
                    active.ordered_list,
                    (m::mail_toolbar_numbered(), Some(keys("7", true))),
                    list(ListKind::Ordered),
                ))
            })
            .child(self.button(
                &roving,
                "link",
                (IconName::Link, IconName::LinkSolid),
                active.link.is_some(),
                (m::mail_toolbar_link(), Some(keys("K", false))),
                |editor, cx| editor.request_link(cx),
            ))
            .when(!self.inline_only, |row| {
                row.child(self.button(
                    &roving,
                    "quote",
                    (IconName::QuoteLeft, IconName::QuoteLeftSolid),
                    active.quote,
                    (m::mail_toolbar_quote(), Some(keys("B", true))),
                    |editor, cx| {
                        editor.edit(cx, |e| {
                            e.toggle_quote();
                        })
                    },
                ))
            })
            .when_some(signature, |row, button| {
                row.child(separator(cx)).child(button)
            })
            .when_some(self.extra, |row, extra| {
                row.child(separator(cx)).child(extra)
            })
    }
}
