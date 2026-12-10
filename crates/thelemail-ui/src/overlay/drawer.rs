use crate::zoom::px;
use std::rc::Rc;

use crate::a11y::A11yStateExt as _;
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use super::layer::{self, Layer};
use super::{Dismiss, MODAL, focus};
use crate::motion::{BASE, EASE, EASE_OUT, SLOW, Spec, animate};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, ShadowToken};

const SLIDE: Spec = Spec::new(SLOW, EASE_OUT);
const FADE: Spec = Spec::new(BASE, EASE);
const TRAVEL: f32 = 1.05;
const SCRIM: f32 = 0.45;
const DEPTH: usize = 20;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Drawer {
    id: ElementId,
    open: bool,
    width: f32,
    content: Vec<AnyElement>,
    on_close: Option<Close>,
    initial_focus: Option<FocusHandle>,
    label: Option<SharedString>,
    theme: Option<Theme>,
}

impl Drawer {
    pub fn new(id: impl Into<ElementId>, width: f32) -> Self {
        Self {
            id: id.into(),
            open: false,
            width,
            content: Vec::new(),
            on_close: None,
            initial_focus: None,
            label: None,
            theme: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn initial_focus(mut self, handle: &FocusHandle) -> Self {
        self.initial_focus = Some(handle.clone());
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

impl ParentElement for Drawer {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl RenderOnce for Drawer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let container = focus::handle(&self.id, "panel", window, cx);
        focus::follow(
            &self.id,
            self.open,
            &container,
            self.initial_focus.clone(),
            window,
            cx,
        );
        let target = if self.open { 1.0 } else { 0.0 };
        let slide = animate(self.child_id("slide"), target, SLIDE, window, cx);
        let fade = animate(self.child_id("fade"), target, FADE, window, cx);
        let cover = layer::cover(&self.id, window, cx);
        if !self.open && slide.settled {
            cover.clear(window, cx);
            return div().into_any_element();
        }

        let viewport = window.viewport_size();
        let offset = -(1.0 - slide.value) * TRAVEL * self.width;
        let scrim = {
            let color = theme.color(ColorToken::FgStrong);
            color.alpha(color.a * SCRIM * fade.value)
        };
        let trap = self.child_id("trap");
        let host_id = self.child_id("host");
        let scrim_id = self.child_id("scrim");
        let escape = self.on_close.clone();
        let backdrop = self.on_close.clone();
        let panel = div()
            .id(self.child_id("panel"))
            .role(Role::Dialog)
            .when_some(self.label.clone(), |el, label| el.aria_label(label))
            .key_context(MODAL)
            .on_action(move |_: &Dismiss, window, cx| {
                if let Some(close) = escape.as_ref() {
                    close(window, cx);
                }
            })
            .occlude()
            .absolute()
            .top_0()
            .left(px(offset))
            .h(viewport.height)
            .w(px(self.width))
            .when(self.open, |el| el.shadow(theme.shadow(ShadowToken::Lg)))
            .children(self.content)
            .focus_trap(trap, &container);

        let host = div()
            .id(host_id)
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .when(self.open, |el| {
                el.child(
                    div()
                        .id(scrim_id)
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .occlude()
                        .bg(scrim)
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            if let Some(close) = backdrop.as_ref() {
                                close(window, cx);
                            }
                        }),
                )
            })
            .child(panel.a11y_state(false, false).modal())
            .child(layer::tracker(cover));

        layer::above(Layer::Transition, DEPTH, host)
    }
}
