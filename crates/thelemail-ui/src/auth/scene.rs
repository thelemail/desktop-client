use std::time::Instant;

use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Bounds, ElementId, Global, Hsla, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, Pixels, RenderOnce, Role, StatefulInteractiveElement, Styled, Window, canvas, div,
    point, relative,
};
use thelemail_i18n::m;

use super::gate::{Gate, Leaf, Shape, door, timing};
use crate::a11y::KeyRingExt as _;
use crate::artwork::Artwork;
use crate::motion::animate;
use crate::overlay::{Align, Placement, Popover};
use crate::rich::Spans;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const SCENE_W: f32 = 715.0;
const GATE_W: f32 = 190.0;
const GATE_ART_W: f32 = 156.0;
const HILLS_W: f32 = (SCENE_W - GATE_W) / 2.0;
const HILLS_OPACITY: f32 = 0.84;
const HILLS_LIFT: f32 = 9.0;
const HILLS_OVERLAP: f32 = 0.09 * HILLS_W;
const PLATE_W: f32 = 500.0;
const CREDIT: f32 = 10.8;
const CREDIT_ROOM: f32 = 20.0;
const SOURCE_W: f32 = 304.0;

#[derive(Default)]
struct CurrentGate(Gate);

impl Global for CurrentGate {}

pub(crate) fn set_gate(gate: Gate, cx: &mut App) {
    cx.set_global(CurrentGate(gate));
}

#[derive(Clone, Copy)]
struct Swing {
    from: f32,
    to: f32,
    since: Instant,
}

fn leaf_angle(id: ElementId, leaf: Leaf, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(
        ElementId::NamedChild(id.clone().into(), "swing".into()),
        cx,
        |_, _| Swing {
            from: target,
            to: target,
            since: now,
        },
    );
    let mut swing = *state.read(cx);
    if swing.to != target {
        swing = Swing {
            from: swing.to,
            to: target,
            since: now,
        };
        state.update(cx, |state, _| *state = swing);
    }
    let (lag, spec) = timing(swing.from, swing.to, leaf);
    let waiting = !cx.reduce_motion() && now.saturating_duration_since(swing.since) < lag;
    if waiting {
        window.request_animation_frame();
    }
    let goal = if waiting { swing.from } else { swing.to };
    animate(id, goal, spec, window, cx).value
}

fn fill(shapes: &[Shape], bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let scale = f32::from(bounds.size.width) / PLATE_W;
    for shape in shapes.iter().filter(|shape| shape.len() > 2) {
        let mut path = PathBuilder::fill();
        for (i, (x, y)) in shape.iter().enumerate() {
            let at = point(
                bounds.origin.x + gpui_kit::px(x * scale),
                bounds.origin.y + gpui_kit::px(y * scale),
            );
            if i == 0 {
                path.move_to(at);
            } else {
                path.line_to(at);
            }
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

fn doors(angles: [f32; 2], theme: Theme) -> impl IntoElement {
    let paper = theme.color(ColorToken::Bg);
    let ink = theme.color(ColorToken::Primary);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (leaf, angle) in Leaf::ALL.into_iter().zip(angles) {
                let (panel, lines) = door(leaf, angle);
                fill(&[panel], bounds, paper, window);
                fill(&lines, bounds, ink, window);
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn credit(id: ElementId, theme: Theme) -> impl IntoElement {
    let trigger_id = ElementId::NamedChild(id.clone().into(), "trigger".into());
    Popover::new(id)
        .placement(Placement::Top)
        .align(Align::Center)
        .width(SOURCE_W)
        .label(m::auth_scene_source())
        .theme(theme)
        .trigger(move |open, toggle, focus| {
            let lit = theme.color(ColorToken::Primary);
            div()
                .id(trigger_id)
                .role(Role::Button)
                .aria_label(m::auth_scene_source())
                .aria_expanded(open)
                .key_ring(&focus, 3.0, &theme)
                .cursor_pointer()
                .whitespace_nowrap()
                .font_family(FONT_SANS.name)
                .text_size(px(CREDIT * FONT_SANS.size_adjust))
                .line_height(px(CREDIT * 1.26))
                .text_color(if open {
                    lit
                } else {
                    theme.color(ColorToken::FgMuted)
                })
                .hover(move |s| s.text_color(lit))
                .on_click(move |_, window, cx| toggle(window, cx))
                .child(Spans::new(&m::auth_scene_credit()).text("credit", &theme))
        })
        .content(move |_| {
            let line = |id: &'static str, text: &thelemail_i18n::Rich, size: f32| {
                div()
                    .text_size(px(size * FONT_SANS.size_adjust))
                    .line_height(relative(1.5))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Spans::new(text).text(id, &theme))
            };
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .font_family(FONT_SANS.name)
                .child(
                    div()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_size(px(14.0 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(m::auth_scene_title()),
                )
                .child(line("story", &m::auth_scene_story(), 13.0))
                .child(line("prints", &m::auth_scene_prints(), 12.0))
        })
}

#[derive(IntoElement)]
pub struct Riverbank {
    id: ElementId,
    gate: Option<Gate>,
    theme: Option<Theme>,
}

impl Riverbank {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            gate: None,
            theme: None,
        }
    }

    pub fn gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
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

impl RenderOnce for Riverbank {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let ink = theme.color(ColorToken::Primary);
        let gate = self
            .gate
            .unwrap_or_else(|| cx.default_global::<CurrentGate>().0);
        let angles = [
            leaf_angle(self.child_id("west"), Leaf::West, gate.angle(), window, cx),
            leaf_angle(self.child_id("east"), Leaf::East, gate.angle(), window, cx),
        ];
        let hills = |art: Artwork, left: bool| {
            div()
                .flex_none()
                .relative()
                .mb(px(HILLS_LIFT))
                .when(left, |el| el.left(px(HILLS_OVERLAP)))
                .when(!left, |el| el.right(px(HILLS_OVERLAP)))
                .opacity(HILLS_OPACITY)
                .child(art.draw(HILLS_W, ink))
        };
        let layer = |art: Artwork| art.draw(GATE_ART_W, ink).absolute().top_0().left_0();
        div()
            .id(self.id.clone())
            .flex()
            .flex_none()
            .items_end()
            .justify_center()
            .w_full()
            .child(hills(Artwork::HillsLeft, true))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .items_center()
                    .w(px(GATE_W))
                    .child(
                        div()
                            .relative()
                            .w(px(GATE_ART_W))
                            .h(px(GATE_ART_W / Artwork::GateBack.aspect()))
                            .child(layer(Artwork::GateBack))
                            .child(doors(angles, theme))
                            .child(layer(Artwork::GateFront)),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom(px(-CREDIT_ROOM))
                            .left_0()
                            .w_full()
                            .flex()
                            .justify_center()
                            .child(credit(self.child_id("credit"), theme)),
                    ),
            )
            .child(hills(Artwork::HillsRight, false))
    }
}
