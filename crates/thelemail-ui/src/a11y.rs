use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    A11ySubtreeBuilder, App, Bounds, Div, Element, ElementId, FocusHandle, GlobalElementId,
    InspectorElementId, InteractiveElement, Interactivity, LayoutId, ParentElement, Pixels, Role,
    Stateful, Styled, Window, accesskit, div,
};

use crate::theme::ActiveTokens as _;
use crate::tokens::ColorToken;

pub struct A11yState<E> {
    inner: E,
    busy: bool,
    disabled: bool,
    invalid: bool,
    modal: bool,
    live: Option<accesskit::Live>,
}

impl<E> A11yState<E> {
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn modal(mut self) -> Self {
        self.modal = true;
        self
    }

    pub fn live(mut self, live: accesskit::Live) -> Self {
        self.live = Some(live);
        self
    }
}

pub trait A11yStateExt: Sized {
    fn a11y_state(self, busy: bool, disabled: bool) -> A11yState<Self> {
        A11yState {
            inner: self,
            busy,
            disabled,
            invalid: false,
            modal: false,
            live: None,
        }
    }
}

impl<E: Element> A11yStateExt for E {}

impl<E: InteractiveElement> InteractiveElement for A11yState<E> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl<E: Element> Element for A11yState<E> {
    type RequestLayoutState = E::RequestLayoutState;
    type PrepaintState = E::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner
            .paint(id, inspector, bounds, layout, prepaint, window, cx)
    }

    fn a11y_role(&self) -> Option<Role> {
        self.inner.a11y_role()
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        self.inner.write_a11y_info(node);
        if self.busy {
            node.set_busy();
        }
        if self.disabled || self.busy {
            node.set_disabled();
        }
        if self.invalid {
            node.set_invalid(accesskit::Invalid::True);
        }
        if self.modal {
            node.set_modal();
        }
        if let Some(live) = self.live {
            node.set_live(live);
        }
    }

    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut A11ySubtreeBuilder,
    ) {
        self.inner.a11y_synthetic_children(prepaint, builder);
    }
}

pub fn keyed_focus(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(id.into(), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
}

pub trait FocusRingExt: Sized {
    fn focus_ring(self, focus: &FocusHandle, radius: f32, window: &Window, cx: &App) -> Self;
}

impl FocusRingExt for Stateful<Div> {
    fn focus_ring(self, focus: &FocusHandle, radius: f32, window: &Window, cx: &App) -> Self {
        let ringed = focus.is_focused(window) && window.last_input_was_keyboard();
        let color = cx.tokens().color(ColorToken::FocusRing);
        let ring = cx.tokens().ring();
        self.track_focus(&focus.clone().tab_index(0))
            .relative()
            .when(ringed, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(-ring))
                        .left(px(-ring))
                        .right(px(-ring))
                        .bottom(px(-ring))
                        .rounded(px(radius + ring))
                        .border(px(ring))
                        .border_color(color),
                )
            })
    }
}

pub trait KeyRingExt: Sized {
    fn key_ring(self, radius: f32, theme: &crate::theme::Theme) -> Self;
}

impl KeyRingExt for Stateful<Div> {
    fn key_ring(self, radius: f32, theme: &crate::theme::Theme) -> Self {
        let ring = theme.color(ColorToken::FocusRing);
        let width = theme.ring();
        let mut clear = ring;
        clear.a = 0.0;
        self.border(px(width))
            .border_color(clear)
            .m(px(-width))
            .rounded(px(radius + width))
            .focus_visible(move |style| style.border_color(ring))
    }
}
