use crate::zoom::px;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::{
    App, AppContext, Context, ElementId, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Render, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::motion::{EASE, FAST, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;

pub const LIST_MIN: f32 = 300.0;
pub const READER_MIN: f32 = 520.0;
pub const LIST_SHARE: f32 = 0.34;
pub const LIST_PREFERRED_MAX: f32 = 480.0;
pub const STEP: f32 = 16.0;
pub const STEP_LARGE: f32 = 64.0;
pub const HIT: f32 = 9.0;
pub const HIT_BEFORE: f32 = 4.0;
const BAR: f32 = 3.0;
const BAR_INSET: f32 = 3.0;
const BAR_RADIUS: f32 = 2.0;
const FADE: Spec = Spec::new(FAST, EASE);

pub fn max_list(host: f32) -> f32 {
    (host - READER_MIN).max(LIST_MIN)
}

pub fn clamp_list(width: f32, host: f32) -> f32 {
    width.round().max(LIST_MIN).min(max_list(host))
}

pub fn list_width(stored: Option<f32>, host: f32) -> f32 {
    let preferred = stored.unwrap_or_else(|| (host * LIST_SHARE).min(LIST_PREFERRED_MAX));
    preferred.min(host - READER_MIN).max(LIST_MIN)
}

pub fn stored_width(raw: Option<u32>) -> Option<f32> {
    raw.map(|w| w as f32).filter(|w| *w >= LIST_MIN)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaneKey {
    Shrink { large: bool },
    Grow { large: bool },
    Min,
    Max,
    Reset,
}

impl PaneKey {
    pub fn of(event: &KeyDownEvent) -> Option<Self> {
        let large = event.keystroke.modifiers.shift;
        match event.keystroke.key.as_str() {
            "left" => Some(Self::Shrink { large }),
            "right" => Some(Self::Grow { large }),
            "home" => Some(Self::Min),
            "end" => Some(Self::Max),
            "enter" => Some(Self::Reset),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaneChange {
    Set(f32),
    Reset,
}

pub fn key_change(key: PaneKey, now: f32, host: f32) -> PaneChange {
    let step = |large: bool| if large { STEP_LARGE } else { STEP };
    match key {
        PaneKey::Shrink { large } => PaneChange::Set(clamp_list(now - step(large), host)),
        PaneKey::Grow { large } => PaneChange::Set(clamp_list(now + step(large), host)),
        PaneKey::Min => PaneChange::Set(LIST_MIN),
        PaneKey::Max => PaneChange::Set(max_list(host)),
        PaneKey::Reset => PaneChange::Reset,
    }
}

type Listener = Rc<dyn Fn(PaneChange, bool, &mut Window, &mut App)>;

#[derive(Clone, Copy)]
struct PaneDrag;

struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[derive(Default)]
struct Grip {
    start_x: Cell<f32>,
    start_width: Cell<f32>,
    live: Cell<Option<f32>>,
    hovered: Cell<bool>,
}

#[derive(IntoElement)]
pub struct PaneDivider {
    id: ElementId,
    now: f32,
    host: f32,
    label: SharedString,
    on_change: Option<Listener>,
    theme: Option<Theme>,
}

impl PaneDivider {
    pub fn new(id: impl Into<ElementId>, now: f32, host: f32) -> Self {
        Self {
            id: id.into(),
            now,
            host,
            label: SharedString::default(),
            on_change: None,
            theme: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn on_change(
        mut self,
        f: impl Fn(PaneChange, bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(f));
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

impl RenderOnce for PaneDivider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let grip = window
            .use_keyed_state(self.child_id("grip"), cx, |_, _| Rc::new(Grip::default()))
            .read(cx)
            .clone();
        let focus = window
            .use_keyed_state(self.child_id("focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let host = self.host;
        let now = self.now;
        if let Some(width) = grip.live.get()
            && !cx.has_active_drag()
        {
            grip.live.set(None);
            if let Some(on_change) = self.on_change.as_ref() {
                on_change(PaneChange::Set(clamp_list(width, host)), true, window, cx);
            }
        }
        let dragging = grip.live.get().is_some();
        let focused = focus.is_focused(window) && window.last_input_was_keyboard();
        let target = if focused {
            theme.color(ColorToken::FocusRing)
        } else if dragging || grip.hovered.get() {
            theme.color(ColorToken::BorderStrong)
        } else {
            gpui_kit::Hsla::transparent_black()
        };
        let bar = ease_color(self.child_id("bar"), target, FADE, window, cx);

        let down = grip.clone();
        let moving = grip.clone();
        let hover = grip.clone();
        let on_move = self.on_change.clone();
        let on_key = self.on_change.clone();
        let on_reset = self.on_change.clone();
        div()
            .id(self.id.clone())
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(now - HIT_BEFORE))
            .w(px(HIT))
            .cursor_col_resize()
            .role(Role::Splitter)
            .aria_label(self.label.clone())
            .aria_numeric_value(f64::from(now.round()))
            .track_focus(&focus.tab_index(0).tab_stop(true))
            .on_hover(move |hovered, window, _| {
                hover.hovered.set(*hovered);
                window.refresh();
            })
            .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
                down.start_x.set(crate::zoom::unzoom(event.position.x));
                down.start_width.set(now);
            })
            .on_drag(PaneDrag, |_, _, _, cx| cx.new(|_| Ghost))
            .on_drag_move::<PaneDrag>(move |event, window, cx| {
                let width = clamp_list(
                    moving.start_width.get() + crate::zoom::unzoom(event.event.position.x)
                        - moving.start_x.get(),
                    host,
                );
                if moving.live.get() == Some(width) {
                    return;
                }
                moving.live.set(Some(width));
                if let Some(on_change) = on_move.as_ref() {
                    on_change(PaneChange::Set(width), false, window, cx);
                }
            })
            .on_click(move |event, window, cx| {
                if event.click_count() == 2
                    && let Some(on_change) = on_reset.as_ref()
                {
                    on_change(PaneChange::Reset, true, window, cx);
                }
            })
            .on_key_down(move |event, window, cx| {
                let Some(key) = PaneKey::of(event) else {
                    return;
                };
                cx.stop_propagation();
                window.prevent_default();
                if let Some(on_change) = on_key.as_ref() {
                    on_change(key_change(key, now, host), true, window, cx);
                }
            })
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(BAR_INSET))
                    .w(px(BAR))
                    .rounded(px(BAR_RADIUS))
                    .bg(bar),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_width_follows_the_web_clamp() {
        assert_eq!(list_width(None, 1000.0), 340.0);
        assert_eq!(list_width(None, 1672.0), 480.0);
        assert_eq!(list_width(None, 712.0), LIST_MIN);
    }

    #[test]
    fn a_stored_width_never_squeezes_the_reader_below_its_minimum() {
        assert_eq!(list_width(Some(700.0), 1032.0), 512.0);
        assert_eq!(list_width(Some(700.0), 1672.0), 700.0);
        assert_eq!(list_width(Some(700.0), 700.0), LIST_MIN);
    }

    #[test]
    fn widths_below_the_minimum_are_not_stored_values() {
        assert_eq!(stored_width(Some(299)), None);
        assert_eq!(stored_width(Some(300)), Some(300.0));
        assert_eq!(stored_width(None), None);
    }

    #[test]
    fn dragging_clamps_between_the_list_and_reader_minimums() {
        assert_eq!(clamp_list(120.4, 1200.0), LIST_MIN);
        assert_eq!(clamp_list(410.6, 1200.0), 411.0);
        assert_eq!(clamp_list(1000.0, 1200.0), 680.0);
        assert_eq!(clamp_list(500.0, 600.0), LIST_MIN);
    }

    #[test]
    fn keys_step_sixteen_or_sixty_four_and_jump_to_the_ends() {
        let host = 1200.0;
        assert_eq!(
            key_change(PaneKey::Shrink { large: false }, 400.0, host),
            PaneChange::Set(384.0)
        );
        assert_eq!(
            key_change(PaneKey::Grow { large: true }, 400.0, host),
            PaneChange::Set(464.0)
        );
        assert_eq!(
            key_change(PaneKey::Grow { large: true }, 660.0, host),
            PaneChange::Set(680.0)
        );
        assert_eq!(
            key_change(PaneKey::Min, 500.0, host),
            PaneChange::Set(300.0)
        );
        assert_eq!(
            key_change(PaneKey::Max, 500.0, host),
            PaneChange::Set(680.0)
        );
        assert_eq!(key_change(PaneKey::Reset, 500.0, host), PaneChange::Reset);
    }
}
