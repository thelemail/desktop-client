use crate::zoom::px;
use gpui_kit::base::text::editor_host::collect_leaf_geometry;
use gpui_kit::{
    AnyElement, App, Bounds, CursorStyle, DispatchPhase, Element, ElementId, ElementInputHandler,
    Entity, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Style, UnderlineStyle, Window,
    fill, relative, size,
};

use std::time::{Duration, Instant};

use super::view::RichEditor;
use crate::theme::ActiveTokens as _;
use crate::tokens::ColorToken;

pub struct EditorElement {
    view: Entity<RichEditor>,
    child: AnyElement,
    work: Duration,
    grow: bool,
}

impl EditorElement {
    pub fn new(view: Entity<RichEditor>, child: AnyElement) -> Self {
        Self {
            view,
            child,
            work: Duration::ZERO,
            grow: false,
        }
    }

    pub fn grow(mut self, grow: bool) -> Self {
        self.grow = grow;
        self
    }
}

pub struct Prepaint {
    hitbox: Hitbox,
    caret: Option<Bounds<Pixels>>,
    marked: Vec<(Point<Pixels>, Pixels)>,
    spelling: Vec<(Point<Pixels>, Pixels)>,
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let started = Instant::now();
        let child = self.child.request_layout(window, cx);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        if !self.grow {
            style.size.height = relative(1.).into();
        }
        let layout = window.request_layout(style, [child], cx);
        self.work += started.elapsed();
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let started = Instant::now();
        let theme = *cx.tokens();
        let decorations = self.view.read(cx).decorations(&theme);
        let child = &mut self.child;
        let (_, geometry) = collect_leaf_geometry(decorations, || child.prepaint(window, cx));
        let (caret, marked, spelling) = self.view.update(cx, |view, _| {
            view.geometry = geometry;
            view.viewport = bounds;
            view.reveal_caret(window);
            (view.caret_rect(), view.marked_lines(), view.spell_lines())
        });
        self.work += started.elapsed();
        Prepaint {
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            caret,
            marked,
            spelling,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        let theme = *cx.tokens();
        let focus = self.view.read(cx).focus.clone();
        if self.view.read(cx).read_only {
            self.child.paint(window, cx);
            let work = self.work + started.elapsed();
            self.view.update(cx, |view, _| view.frame_work = work);
            return;
        }
        let focused = focus.is_focused(window);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        self.child.paint(window, cx);
        window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
            let squiggle = UnderlineStyle {
                thickness: px(1.),
                color: Some(theme.color(ColorToken::Danger500)),
                wavy: true,
            };
            for (origin, width) in &prepaint.spelling {
                window.paint_underline(*origin, *width, &squiggle);
            }
            for (origin, width) in &prepaint.marked {
                window.paint_quad(fill(
                    Bounds::new(*origin, size(*width, px(1.5))),
                    theme.color(ColorToken::Fg),
                ));
            }
            let visible = self.view.read(cx).caret_visible;
            if focused
                && visible
                && let Some(caret) = prepaint.caret
            {
                window.paint_quad(fill(caret, theme.color(ColorToken::Fg)));
            }
        });

        let work = self.work + started.elapsed();
        self.view.update(cx, |view, _| view.frame_work = work);
        let view = self.view.clone();
        let hitbox = prepaint.hitbox.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                return;
            }
            if event.button == MouseButton::Right {
                view.update(cx, |view, cx| {
                    view.context_click(event.position, window, cx)
                });
                return;
            }
            if event.button != MouseButton::Left {
                return;
            }
            view.update(cx, |view, cx| {
                view.mouse_down(
                    event.position,
                    event.click_count,
                    event.modifiers.shift,
                    window,
                    cx,
                )
            });
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            if !view.read(cx).dragging() {
                return;
            }
            view.update(cx, |view, cx| view.mouse_drag(event.position, cx));
            window.refresh();
        });
        let view = self.view.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            view.update(cx, |view, _| view.mouse_up());
        });
    }
}
