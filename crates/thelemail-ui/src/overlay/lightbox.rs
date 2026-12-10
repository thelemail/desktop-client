use crate::zoom::px;
use std::rc::Rc;

use crate::a11y::A11yStateExt as _;
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use super::dialog::Action;
use super::layer::{self, Layer};
use super::{Dismiss, MODAL, focus};
use crate::motion::{DIALOG, Moving as _, OVERLAY};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, RADIUS_PANEL};

const EDGE: f32 = 24.0;
const HEIGHT: f32 = 0.9;
const ACCENT: f32 = 3.0;

#[derive(IntoElement)]
pub struct Lightbox {
    id: ElementId,
    open: bool,
    width: f32,
    label: Option<SharedString>,
    body: Vec<AnyElement>,
    initial_focus: Option<FocusHandle>,
    on_close: Option<Action>,
    theme: Option<Theme>,
}

impl Lightbox {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            open: false,
            width: 960.0,
            label: None,
            body: Vec::new(),
            initial_focus: None,
            on_close: None,
            theme: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.body.push(child.into_any_element());
        self
    }

    pub fn initial_focus(mut self, handle: &FocusHandle) -> Self {
        self.initial_focus = Some(handle.clone());
        self
    }

    pub fn on_close(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(handler));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn child_id(&self, name: &'static str) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }
}

impl RenderOnce for Lightbox {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let (trap, host_id, scrim_id) = (
            self.child_id("trap"),
            self.child_id("host"),
            self.child_id("scrim-hit"),
        );
        let body = std::mem::take(&mut self.body);
        let viewport = window.viewport_size();
        let container = focus::handle(&self.id, "panel", window, cx);
        focus::follow(
            &self.id,
            self.open,
            &container,
            self.initial_focus.clone(),
            window,
            cx,
        );
        let scrim = OVERLAY.sample(self.child_id("scrim"), self.open, window, cx);
        let panel = DIALOG.sample(self.child_id("panel-look"), self.open, window, cx);
        let cover = layer::cover(&self.id, window, cx);
        if !scrim.present && !panel.present {
            cover.clear(window, cx);
            return div().into_any_element();
        }

        let width = px(self.width).min(viewport.width - px(EDGE * 2.0));
        let height = (viewport.height * HEIGHT).min(viewport.height - px(EDGE * 2.0));
        let escape = self.on_close.clone();
        let surface = div()
            .id(self.child_id("surface"))
            .key_context(MODAL)
            .role(Role::Dialog)
            .when_some(self.label.clone(), |el, label| el.aria_label(label))
            .on_action(move |_: &Dismiss, window, cx| {
                if let Some(close) = escape.as_ref() {
                    close(window, cx);
                }
            })
            .occlude()
            .relative()
            .flex()
            .flex_col()
            .w(width)
            .h(height)
            .overflow_hidden()
            .bg(theme.color(ColorToken::Surface))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .rounded(px(RADIUS_PANEL))
            .look(&panel)
            .font_family(FONT_SANS.name)
            .text_color(theme.color(ColorToken::Fg))
            .child(
                div()
                    .flex_none()
                    .h(px(ACCENT))
                    .bg(theme.color(ColorToken::Pine600)),
            )
            .children(body)
            .focus_trap(trap, &container);

        let backdrop_close = self.on_close;
        let host = div()
            .id(host_id)
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id(scrim_id)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .bg(theme.color(ColorToken::Scrim))
                    .opacity(scrim.opacity)
                    .on_mouse_down(gpui_kit::MouseButton::Left, move |_, window, cx| {
                        if let Some(close) = backdrop_close.as_ref() {
                            close(window, cx);
                        }
                    }),
            )
            .child(surface.a11y_state(false, false).modal())
            .child(layer::tracker(cover));

        layer::host(Layer::Dialog, host)
    }
}
