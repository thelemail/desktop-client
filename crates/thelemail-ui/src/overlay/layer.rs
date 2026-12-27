use crate::zoom::px;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, Bounds, ElementId, Global, IntoElement, ParentElement,
    Pixels, Styled, Window, anchored, canvas, deferred, div, point,
};

use crate::tokens::{Z_DIALOG, Z_POPOVER, Z_TOAST};

pub const Z_TRANSITION: u32 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    Transition,
    Dialog,
    Popover,
    Toast,
}

impl Layer {
    pub const fn z(self) -> u32 {
        match self {
            Self::Transition => Z_TRANSITION,
            Self::Dialog => Z_DIALOG,
            Self::Popover => Z_POPOVER,
            Self::Toast => Z_TOAST,
        }
    }

    pub const fn priority(self) -> usize {
        self.z() as usize
    }
}

pub fn host(layer: Layer, child: impl IntoElement) -> AnyElement {
    deferred(anchored().position(point(px(0.0), px(0.0))).child(child))
        .with_priority(layer.priority())
        .into_any_element()
}

pub fn above(layer: Layer, depth: usize, child: impl IntoElement) -> AnyElement {
    deferred(anchored().position(point(px(0.0), px(0.0))).child(child))
        .with_priority(layer.priority() + depth)
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Surface,
    Cover,
}

type Key = (AnyWindowHandle, Kind, ElementId);

#[derive(Default)]
struct Registry {
    rects: HashMap<Key, Bounds<Pixels>>,
}

impl Registry {
    fn of(&self, window: AnyWindowHandle, kind: Kind) -> impl Iterator<Item = Bounds<Pixels>> {
        self.rects
            .iter()
            .filter(move |((w, k, _), _)| *w == window && *k == kind)
            .map(|(_, bounds)| *bounds)
    }

    fn covered(&self, window: AnyWindowHandle) -> bool {
        let covers: Vec<_> = self.of(window, Kind::Cover).collect();
        self.of(window, Kind::Surface)
            .any(|surface| covers.iter().any(|cover| cover.intersects(&surface)))
    }
}

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Registry>>);

impl Global for Shared {}

fn shared(cx: &mut App) -> Shared {
    cx.default_global::<Shared>().clone()
}

pub(crate) struct Entry {
    shared: Shared,
    key: Key,
}

impl Entry {
    fn new(shared: Shared, key: Key) -> Self {
        Self { shared, key }
    }

    pub(crate) fn set(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let mut registry = self.shared.0.borrow_mut();
        let before = registry.covered(self.key.0);
        let changed = registry.rects.insert(self.key.clone(), bounds) != Some(bounds);
        if changed && registry.covered(self.key.0) != before {
            redraw(window, cx);
        }
    }

    pub(crate) fn clear(&self, window: &mut Window, cx: &mut App) {
        let mut registry = self.shared.0.borrow_mut();
        let before = registry.covered(self.key.0);
        if registry.rects.remove(&self.key).is_some() && registry.covered(self.key.0) != before {
            redraw(window, cx);
        }
    }
}

pub(crate) fn redraw(window: &mut Window, cx: &mut App) {
    window.defer(cx, |window, _| window.refresh());
}

impl Drop for Entry {
    fn drop(&mut self) {
        if let Ok(mut registry) = self.shared.0.try_borrow_mut() {
            registry.rects.remove(&self.key);
        }
    }
}

fn entry(kind: Kind, id: ElementId, window: &mut Window, cx: &mut App) -> Rc<Entry> {
    let handle = window.window_handle();
    let registry = shared(cx);
    let state_id = ElementId::NamedChild(
        id.clone().into(),
        match kind {
            Kind::Surface => "native-surface",
            Kind::Cover => "overlay-cover",
        }
        .into(),
    );
    window
        .use_keyed_state(state_id, cx, move |_, _| {
            Rc::new(Entry::new(registry, (handle, kind, id)))
        })
        .read(cx)
        .clone()
}

pub(crate) fn cover(id: &ElementId, window: &mut Window, cx: &mut App) -> Rc<Entry> {
    entry(Kind::Cover, id.clone(), window, cx)
}

fn track(entry: Rc<Entry>, clip: bool) -> impl IntoElement {
    div().absolute().top_0().left_0().size_full().child(
        canvas(
            move |bounds, window, cx| {
                let bounds = if clip {
                    visible(bounds, window.content_mask().bounds)
                } else {
                    bounds
                };
                entry.set(bounds, window, cx);
            },
            |_, _, _, _| {},
        )
        .size_full(),
    )
}

pub(crate) fn tracker(entry: Rc<Entry>) -> impl IntoElement {
    track(entry, false)
}

fn visible(bounds: Bounds<Pixels>, mask: Bounds<Pixels>) -> Bounds<Pixels> {
    let clipped = bounds.intersect(&mask);
    if clipped.size.width <= px(0.0) || clipped.size.height <= px(0.0) {
        Bounds::default()
    } else {
        clipped
    }
}

pub fn native_surface(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> AnyElement {
    track(entry(Kind::Surface, id.into(), window, cx), true).into_any_element()
}

pub fn overlay_cover(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> AnyElement {
    tracker(cover(&id.into(), window, cx)).into_any_element()
}

pub fn covered(window: &Window, cx: &App) -> bool {
    cx.try_global::<Shared>()
        .is_some_and(|shared| shared.0.borrow().covered(window.window_handle()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::size;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    #[test]
    fn layers_keep_the_web_order() {
        assert!(Layer::Transition.priority() < Layer::Dialog.priority());
        assert!(Layer::Dialog.priority() < Layer::Popover.priority());
        assert!(Layer::Popover.priority() < Layer::Toast.priority());
        assert_eq!(Layer::Dialog.z(), 1100);
        assert_eq!(Layer::Toast.z(), 1300);
    }

    #[test]
    fn a_surface_counts_only_where_it_is_on_screen() {
        let pane = rect(400.0, 100.0, 800.0, 600.0);
        let body = rect(400.0, -900.0, 800.0, 3000.0);
        assert_eq!(visible(body, pane), pane);
        let scrolled_away = rect(400.0, -900.0, 800.0, 400.0);
        assert_eq!(visible(scrolled_away, pane), Bounds::default());
    }

    #[test]
    fn a_popup_over_the_header_does_not_cover_a_scrolled_body() {
        let pane = rect(400.0, 100.0, 800.0, 600.0);
        let body = rect(400.0, -900.0, 800.0, 3000.0);
        let badge_popup = rect(500.0, 40.0, 240.0, 50.0);
        assert!(body.intersects(&badge_popup));
        assert!(!visible(body, pane).intersects(&badge_popup));
    }
}
