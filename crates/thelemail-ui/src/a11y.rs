use crate::zoom::px;
use gpui_kit::{
    A11ySubtreeBuilder, App, BorderStyle, Bounds, Div, Element, ElementId, FocusHandle,
    GlobalElementId, InspectorElementId, InteractiveElement, Interactivity, IntoElement, LayoutId,
    ParentElement, Pixels, Role, Stateful, Styled, Window, accesskit, canvas, div, quad,
    transparent_black,
};

use crate::face::paint_ring;
use crate::theme::Theme;
use crate::tokens::ColorToken;
use crate::tokens::RADIUS_CONTROL;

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

const CLEARANCE: f32 = 2.0;

fn ring(focus: FocusHandle, radius: f32, theme: &Theme) -> impl IntoElement {
    let (color, width) = (theme.color(ColorToken::FocusRing), theme.ring());
    let reach = if radius > 0.0 { CLEARANCE + width } else { 0.0 };
    div()
        .absolute()
        .top(px(-reach))
        .left(px(-reach))
        .right(px(-reach))
        .bottom(px(-reach))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if focus.is_focused(window) && window.last_input_was_keyboard() {
                        if radius == RADIUS_CONTROL {
                            paint_ring(bounds, reach, width, color, window);
                            return;
                        }
                        window.paint_quad(quad(
                            bounds,
                            px(if radius > 0.0 { radius + reach } else { 0.0 }),
                            transparent_black(),
                            px(width),
                            color,
                            BorderStyle::Solid,
                        ));
                    }
                },
            )
            .size_full(),
        )
}

pub trait KeyRingExt: Sized {
    fn key_ring(self, focus: &FocusHandle, radius: f32, theme: &Theme) -> Self;
}

impl KeyRingExt for Stateful<Div> {
    fn key_ring(self, focus: &FocusHandle, radius: f32, theme: &Theme) -> Self {
        self.track_focus(focus)
            .relative()
            .child(ring(focus.clone(), radius, theme))
    }
}
