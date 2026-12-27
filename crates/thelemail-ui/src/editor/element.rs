use crate::zoom::px;
use gpui_kit::base::text::editor_host::collect_leaf_geometry;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, CursorStyle, DispatchPhase, Display, Edges, Element,
    ElementId, ElementInputHandler, Entity, FlexDirection, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, ScrollHandle, Style, UnderlineStyle, Window, fill, point, relative, size,
};

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::flow::{self, Slot};
use super::view::RichEditor;
use crate::scroll_area::Scope;
use crate::theme::ActiveTokens as _;
use crate::tokens::ColorToken;

const REVEAL_MARGIN: f32 = 12.0;

pub struct EditorElement {
    view: Entity<RichEditor>,
    padding: Edges<Pixels>,
    work: Duration,
}

impl EditorElement {
    pub fn new(view: Entity<RichEditor>, padding: Edges<Pixels>) -> Self {
        Self {
            view,
            padding,
            work: Duration::ZERO,
        }
    }
}

pub struct RowLayout {
    ix: usize,
    layout: LayoutId,
    element: AnyElement,
}

pub struct Prepaint {
    hitbox: Hitbox,
    caret: Option<Bounds<Pixels>>,
    marked: Vec<(Point<Pixels>, Pixels)>,
    spelling: Vec<(Point<Pixels>, Pixels)>,
}

fn place_caret(
    view: &Entity<RichEditor>,
    ix: usize,
    row: LayoutId,
    viewport: Bounds<Pixels>,
    handle: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(item) = view.update(cx, |view, cx| view.item(ix, window, cx)) else {
        return;
    };
    let bounds = window.layout_bounds(row);
    let mut element = item.render(window, cx);
    let space = size(
        AvailableSpace::Definite(bounds.size.width),
        AvailableSpace::MinContent,
    );
    let measured = window.transact(|window| {
        let (_, geometry) = collect_leaf_geometry(HashMap::new(), || {
            element.prepaint_as_root(bounds.origin, space, window, cx)
        });
        Err::<(), _>(geometry)
    });
    let Err(geometry) = measured else {
        return;
    };
    let Some(caret) = view.read(cx).caret_in(&geometry) else {
        return;
    };
    let offset = handle.offset();
    let y = flow::reveal(
        offset.y,
        viewport.top()..viewport.bottom(),
        caret.top()..caret.bottom(),
        px(REVEAL_MARGIN),
    );
    if y != offset.y {
        handle.set_offset(point(offset.x, y));
    }
}

impl Element for EditorElement {
    type RequestLayoutState = Vec<RowLayout>;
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
    ) -> (LayoutId, Vec<RowLayout>) {
        let started = Instant::now();
        let scope = Scope::current();
        let handle = scope.as_ref().map(|scope| scope.handle().clone());
        let focused = self.view.read(cx).focus.is_focused(window);
        let (slots, reveal) = self
            .view
            .update(cx, |view, _| view.begin_frame(handle, focused));
        let mut rows = Vec::with_capacity(slots.len());
        let mut children = Vec::with_capacity(slots.len());
        for slot in slots {
            match slot {
                Slot::Row(ix) => {
                    let item = self.view.update(cx, |view, cx| view.item(ix, window, cx));
                    let Some(item) = item else {
                        continue;
                    };
                    let mut element = item.render(window, cx);
                    let layout = element.request_layout(window, cx);
                    children.push(layout);
                    rows.push(RowLayout {
                        ix,
                        layout,
                        element,
                    });
                }
                Slot::Gap(height) => {
                    let mut style = Style::default();
                    style.size.height = height.into();
                    style.flex_shrink = 0.;
                    children.push(window.request_layout(style, [], cx));
                }
            }
        }
        if let Some(scope) = scope
            && let Some(reveal) = reveal
            && let Some(row) = rows.iter().find(|row| row.ix == reveal.row)
        {
            let view = self.view.clone();
            let layout = row.layout;
            scope.before_placement(move |viewport, handle, window, cx| {
                if reveal.shown_in != Some(viewport.size) {
                    place_caret(&view, reveal.row, layout, viewport, handle, window, cx)
                }
            });
        }
        let mut style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            flex_grow: 1.,
            flex_shrink: 0.,
            padding: self.padding.map(|edge| (*edge).into()),
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        let layout = window.request_layout(style, children, cx);
        self.work += started.elapsed();
        (layout, rows)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        rows: &mut Vec<RowLayout>,
        window: &mut Window,
        cx: &mut App,
    ) -> Prepaint {
        let started = Instant::now();
        let theme = *cx.tokens();
        let shown: HashSet<usize> = rows.iter().map(|row| row.ix).collect();
        let decorations = self.view.read(cx).decorations(&theme, &shown);
        let (_, geometry) = collect_leaf_geometry(decorations, || {
            for row in rows.iter_mut() {
                row.element.prepaint(window, cx);
            }
        });
        let heights: Vec<_> = rows
            .iter()
            .map(|row| (row.ix, window.layout_bounds(row.layout).size.height))
            .collect();
        let padding = self.padding;
        let (settled, caret, marked, spelling) = self.view.update(cx, |view, _| {
            let settled = view.end_frame(geometry, bounds, padding, &heights);
            (
                settled,
                view.caret_rect(),
                view.marked_lines(),
                view.spell_lines(),
            )
        });
        if !settled {
            window.refresh();
        }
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
        rows: &mut Vec<RowLayout>,
        prepaint: &mut Prepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let started = Instant::now();
        let theme = *cx.tokens();
        let focus = self.view.read(cx).focus.clone();
        if self.view.read(cx).read_only {
            for row in rows.iter_mut() {
                row.element.paint(window, cx);
            }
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
        for row in rows.iter_mut() {
            row.element.paint(window, cx);
        }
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
