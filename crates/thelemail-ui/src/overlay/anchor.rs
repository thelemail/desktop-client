use crate::zoom::px;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{Align, Placement, Positioner};
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, ElementId, IntoElement, ParentElement, Pixels, Point, Styled,
    Window, canvas, deferred, div,
};

use super::layer::{self, Layer};

const MARGIN: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Side {
        trigger: Bounds<Pixels>,
        placement: Placement,
        align: Align,
        offset: Pixels,
    },
    At(Point<Pixels>),
}

pub fn bounds_of(slot: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .child(canvas(move |bounds, _, _| slot.set(bounds), |_, _, _, _| {}).size_full())
}

pub(crate) fn slot(
    id: &ElementId,
    name: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Rc<Cell<Bounds<Pixels>>> {
    window
        .use_keyed_state(
            ElementId::NamedChild(id.clone().into(), name.into()),
            cx,
            |_, _| Rc::new(Cell::new(Bounds::default())),
        )
        .read(cx)
        .clone()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn anchored(
    id: &ElementId,
    layer: Layer,
    depth: usize,
    place: Place,
    on_bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    child: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    position(id, layer, depth, place, on_bounds, true, child, window, cx)
}

pub fn anchored_passive(
    id: &ElementId,
    layer: Layer,
    depth: usize,
    place: Place,
    child: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    position(id, layer, depth, place, None, false, child, window, cx)
}

#[allow(clippy::too_many_arguments)]
fn position(
    id: &ElementId,
    layer: Layer,
    depth: usize,
    place: Place,
    on_bounds: Option<Rc<Cell<Bounds<Pixels>>>>,
    occlude: bool,
    child: impl IntoElement,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let cover = layer::cover(id, window, cx);
    let positioner = match place {
        Place::Side {
            trigger,
            placement,
            align,
            offset,
        } => Positioner::side(trigger)
            .placement(placement)
            .align(align)
            .offset(offset),
        Place::At(point) => Positioner::corner(Anchor::TopLeft, point),
    };
    let positioner = if occlude {
        positioner.occlude()
    } else {
        positioner
    };
    let positioner = positioner.margin(px(MARGIN));

    let tracked = div().relative().child(child).child(
        div().absolute().top_0().left_0().size_full().child(
            canvas(
                move |bounds, window, cx| {
                    cover.set(bounds, window, cx);
                    if let Some(slot) = on_bounds.as_ref() {
                        slot.set(bounds);
                    }
                },
                |_, _, _, _| {},
            )
            .size_full(),
        ),
    );

    deferred(positioner.child(tracked))
        .with_priority(layer.priority() + depth)
        .into_any_element()
}
