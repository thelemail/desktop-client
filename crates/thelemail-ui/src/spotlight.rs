use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, Bounds, ElementId, Global, IntoElement, ParentElement, Pixels, SharedString,
    Styled, Window, div,
};

use crate::face::{Face, FaceExt as _};
use crate::motion::{EASE, progress};
use crate::overlay::bounds_of;
use crate::theme::Theme;
use crate::tokens::ColorToken;
use crate::zoom::px;

const HOLD: Duration = Duration::from_millis(1100);
const FADE: Duration = Duration::from_millis(700);
const REACH_X: f32 = 12.0;
const REACH_Y: f32 = 3.0;

struct Spotlight {
    target: ElementId,
    since: Option<Instant>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

#[derive(Default)]
struct Current(Option<Spotlight>);

impl Global for Current {}

pub fn point(target: impl Into<SharedString>, cx: &mut App) {
    cx.set_global(Current(Some(Spotlight {
        target: ElementId::Name(target.into()),
        since: None,
        bounds: Rc::default(),
    })));
}

pub fn clear(cx: &mut App) {
    cx.set_global(Current(None));
}

pub fn found(cx: &App) -> Option<Bounds<Pixels>> {
    let spot = cx.try_global::<Current>()?.0.as_ref()?;
    let bounds = spot.bounds.get();
    (bounds.size.height > gpui_kit::px(0.0)).then_some(bounds)
}

pub(crate) fn mark(
    id: &ElementId,
    theme: Theme,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let current = cx.try_global::<Current>()?.0.as_ref()?;
    if current.target != *id {
        return None;
    }
    let now = cx.background_executor().now();
    let since = current.since.unwrap_or(now);
    let bounds = current.bounds.clone();
    let elapsed = now.duration_since(since);
    if elapsed >= HOLD + FADE {
        clear(cx);
        return None;
    }
    if let Some(spot) = cx.global_mut::<Current>().0.as_mut() {
        spot.since = Some(since);
    }
    let fade = if cx.reduce_motion() {
        0.0
    } else {
        progress(elapsed, HOLD, FADE, EASE)
    };
    window.request_animation_frame();
    Some(
        div()
            .absolute()
            .top(px(-REACH_Y))
            .bottom(px(-REACH_Y))
            .left(px(-REACH_X))
            .right(px(-REACH_X))
            .opacity(1.0 - fade)
            .face(Face::new(theme.color(ColorToken::Pine100)))
            .child(bounds_of(bounds))
            .into_any_element(),
    )
}
