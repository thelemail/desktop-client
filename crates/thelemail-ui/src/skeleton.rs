use std::time::Duration;

use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, Hsla, InteractiveElement, IntoElement, Length, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, linear_color_stop,
    linear_gradient, relative,
};
use thelemail_i18n::m;

use crate::a11y::A11yStateExt as _;
use crate::badge::Badge;
use crate::motion::{Bezier, Curve, EASE, mix, progress, pulse, shimmer};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, RADIUS_AVATAR, RADIUS_CONTROL};

const BAR_HEIGHT: f32 = 10.0;
const BAR_RADIUS: f32 = 5.0;
const SWEEP_LIGHT: f32 = 0.45;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Animation {
    #[default]
    Shimmer,
    Pulse,
    Still,
}

#[derive(IntoElement)]
pub struct Skeleton {
    id: ElementId,
    width: Length,
    height: f32,
    radius: f32,
    animation: Animation,
    fill: Option<Hsla>,
    opacity: f32,
    theme: Option<Theme>,
}

impl Skeleton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            width: relative(1.0).into(),
            height: BAR_HEIGHT,
            radius: BAR_RADIUS,
            animation: Animation::default(),
            fill: None,
            opacity: 1.0,
            theme: None,
        }
    }

    pub fn w(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn animation(mut self, animation: Animation) -> Self {
        self.animation = animation;
        self
    }

    pub fn fill(mut self, fill: Hsla) -> Self {
        self.fill = Some(fill);
        self
    }

    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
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

impl RenderOnce for Skeleton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let base = self
            .fill
            .unwrap_or_else(|| theme.color(ColorToken::Skeleton));
        let moving = !cx.reduce_motion();
        let opacity = match self.animation {
            Animation::Pulse if moving => self.opacity * pulse(self.child_id("pulse"), window, cx),
            _ => self.opacity,
        };
        let sweep = (moving && self.animation == Animation::Shimmer).then(|| {
            let phase = shimmer(self.child_id("shimmer"), window, cx);
            let light = mix(base, theme.color(ColorToken::Surface), SWEEP_LIGHT);
            let clear = light.alpha(0.0);
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(phase * 2.0 - 1.0))
                .w(relative(1.0))
                .flex()
                .child(div().flex_1().bg(linear_gradient(
                    90.0,
                    linear_color_stop(clear, 0.0),
                    linear_color_stop(light, 1.0),
                )))
                .child(div().flex_1().bg(linear_gradient(
                    90.0,
                    linear_color_stop(light, 0.0),
                    linear_color_stop(clear, 1.0),
                )))
        });
        div()
            .id(self.id)
            .flex_none()
            .relative()
            .overflow_hidden()
            .w(self.width)
            .h(px(self.height))
            .rounded(px(self.radius))
            .bg(base)
            .opacity(opacity)
            .children(sweep)
    }
}

const LIST_ROWS: usize = 9;
const LIST_WIDTHS: [f32; 9] = [0.62, 0.78, 0.54, 0.70, 0.84, 0.58, 0.74, 0.66, 0.80];
const LIST_SEAL: f32 = 22.0;
const LIST_GAP: f32 = 10.0;
const LIST_LINE: f32 = 9.0;
const LIST_PREVIEW: f32 = 8.0;
const LIST_STACK_GAP: f32 = 7.0;
const LIST_TOP_GAP: f32 = 12.0;
const LIST_DATE: f32 = 44.0;
const LIST_SENDER: f32 = 0.34;
const LIST_PREVIEW_WIDTH: f32 = 0.88;
const LIST_PREVIEW_OPACITY: f32 = 0.6;
const LIST_SEAL_FILL: f32 = 0.08;

struct Pad {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

const LIST_PAD: Pad = Pad {
    top: 9.0,
    right: 14.0,
    bottom: 10.0,
    left: 13.0,
};

const LIST_PAD_NARROW: Pad = Pad {
    top: 12.0,
    right: 12.0,
    bottom: 12.0,
    left: 10.0,
};

pub fn list_width(row: usize) -> f32 {
    LIST_WIDTHS[row % LIST_WIDTHS.len()]
}

#[derive(IntoElement)]
pub struct ListSkeleton {
    id: ElementId,
    rows: usize,
    label: Option<SharedString>,
    theme: Option<Theme>,
}

impl ListSkeleton {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: LIST_ROWS,
            label: None,
            theme: None,
        }
    }

    pub fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn row_id(&self, row: usize, part: &'static str) -> ElementId {
        ElementId::NamedChild(
            ElementId::NamedChild(self.id.clone().into(), format!("row-{row}").into()).into(),
            part.into(),
        )
    }
}

impl RenderOnce for ListSkeleton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let pad = if crate::layout::nav_is_drawer(crate::zoom::unzoom(window.viewport_size().width))
        {
            &LIST_PAD_NARROW
        } else {
            &LIST_PAD
        };
        let seal = theme.color(ColorToken::FgStrong);
        let seal = seal.alpha(seal.a * LIST_SEAL_FILL);
        let bar = |id: ElementId| {
            Skeleton::new(id)
                .h(LIST_LINE)
                .radius(RADIUS_CONTROL)
                .theme(theme)
        };
        let label: SharedString = self
            .label
            .clone()
            .unwrap_or_else(|| m::mail_list_loading().into());
        let rows = (0..self.rows).map(|row| {
            div()
                .flex()
                .gap(px(LIST_GAP))
                .pt(px(pad.top))
                .pr(px(pad.right))
                .pb(px(pad.bottom))
                .pl(px(pad.left))
                .border_b_1()
                .border_color(theme.color(ColorToken::BorderSoft))
                .child(
                    Skeleton::new(self.row_id(row, "seal"))
                        .w(px(LIST_SEAL))
                        .h(LIST_SEAL)
                        .radius(RADIUS_AVATAR)
                        .fill(seal)
                        .animation(Animation::Still)
                        .theme(theme),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(LIST_STACK_GAP))
                        .pt(px(3.0))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(px(LIST_TOP_GAP))
                                .child(bar(self.row_id(row, "from")).w(relative(LIST_SENDER)))
                                .child(bar(self.row_id(row, "date")).w(px(LIST_DATE))),
                        )
                        .child(bar(self.row_id(row, "subject")).w(relative(list_width(row))))
                        .child(
                            bar(self.row_id(row, "preview"))
                                .w(relative(LIST_PREVIEW_WIDTH))
                                .h(LIST_PREVIEW)
                                .opacity(LIST_PREVIEW_OPACITY),
                        ),
                )
        });
        div()
            .id(self.id.clone())
            .w_full()
            .flex()
            .flex_col()
            .role(Role::Status)
            .aria_label(label)
            .children(rows)
            .a11y_state(true, false)
    }
}

const LETTER_MEASURE: f32 = 620.0;
const LETTER_ROW: f32 = 26.0;
const LETTER_LINE: f32 = 12.0;
const LETTER_RADIUS: f32 = 4.0;
const LETTER_BREAK: f32 = 14.0;
const LETTER_FILL: f32 = 0.135;
const LETTER_LIGHT: f32 = 0.57;
const LETTER_BELOW_LABEL: f32 = 20.0;
const LETTER_MEDIUM: f32 = 550.0;
const LETTER_NARROW: f32 = 290.0;
const LETTER_IN: Duration = Duration::from_millis(185);
const TIDE_PERIOD: Duration = Duration::from_millis(2550);
const TIDE_RUN: f32 = 0.68;
const TIDE_CURVE: Curve = Curve::Bezier(Bezier::new(0.36, 0.03, 0.18, 0.98));

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LetterLine {
    pub width: f32,
    pub above: f32,
    pub below: f32,
    pub delay: u64,
}

pub fn letter_lines(available: f32) -> Vec<LetterLine> {
    let measure = available.min(LETTER_MEASURE);
    let line = |share: f32, delay| LetterLine {
        width: measure * share,
        above: 0.0,
        below: 0.0,
        delay,
    };
    let mut lines = vec![LetterLine {
        below: LETTER_BREAK,
        width: (measure * 0.25).min(77.0),
        ..line(1.0, 0)
    }];
    lines.push(line(
        if available <= LETTER_MEDIUM {
            0.94
        } else {
            0.90
        },
        65,
    ));
    if available <= LETTER_NARROW {
        lines.push(line(0.86, 105));
        lines.push(line(0.37, 135));
    } else if available <= LETTER_MEDIUM {
        lines.push(line(0.62, 105));
    }
    lines.push(LetterLine {
        above: LETTER_BREAK,
        width: (measure * 0.54).min(176.0),
        ..line(1.0, 175)
    });
    lines.push(LetterLine {
        width: (measure * 0.21).min(53.0),
        ..line(1.0, 210)
    });
    lines
}

pub fn tide(elapsed: Duration, delay: Duration) -> Option<f32> {
    let since = elapsed.checked_sub(delay)?;
    let turn = since.as_secs_f32() % TIDE_PERIOD.as_secs_f32() / TIDE_PERIOD.as_secs_f32();
    (turn < TIDE_RUN).then(|| TIDE_CURVE.value(f64::from(turn / TIDE_RUN)) as f32)
}

#[derive(IntoElement)]
pub struct BodyPending {
    id: ElementId,
    width: f32,
    label: Option<SharedString>,
    theme: Option<Theme>,
}

impl BodyPending {
    pub fn new(id: impl Into<ElementId>, width: f32) -> Self {
        Self {
            id: id.into(),
            width,
            label: None,
            theme: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn child_id(&self, name: impl Into<SharedString>) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }
}

impl RenderOnce for BodyPending {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let page = theme.color(ColorToken::Bg);
        let base = mix(page, theme.color(ColorToken::FgMuted), LETTER_FILL);
        let light = page.alpha(LETTER_LIGHT);
        let clear = page.alpha(0.0);
        let now = cx.background_executor().now();
        let started = *window
            .use_keyed_state(self.child_id("started"), cx, |_, _| now)
            .read(cx);
        let elapsed = now.saturating_duration_since(started);
        let moving = !cx.reduce_motion();
        let shown = if moving {
            window.request_animation_frame();
            progress(elapsed, Duration::ZERO, LETTER_IN, EASE)
        } else {
            1.0
        };
        let half = |from, to| {
            div().flex_1().bg(linear_gradient(
                90.0,
                linear_color_stop(from, 0.0),
                linear_color_stop(to, 1.0),
            ))
        };
        let lines = letter_lines(self.width).into_iter().map(|line| {
            let sweep = moving
                .then(|| tide(elapsed, Duration::from_millis(line.delay)))
                .flatten()
                .map(|at| {
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(at * 2.09 - 1.04))
                        .w(relative(1.0))
                        .flex()
                        .child(half(clear, light))
                        .child(half(light, clear))
                });
            div()
                .flex()
                .items_center()
                .h(px(LETTER_ROW))
                .mt(px(line.above))
                .mb(px(line.below))
                .child(
                    div()
                        .relative()
                        .overflow_hidden()
                        .w(px(line.width))
                        .h(px(LETTER_LINE))
                        .rounded(px(LETTER_RADIUS))
                        .bg(base)
                        .children(sweep),
                )
        });
        let badge = self
            .label
            .clone()
            .map(|label| Badge::pending(self.child_id("label"), label).theme(theme));
        let labelled = badge.is_some();
        div()
            .id(self.id.clone())
            .w_full()
            .opacity(shown)
            .children(badge.map(|badge| div().flex().child(badge)))
            .child(
                div()
                    .when(labelled, |el| el.mt(px(LETTER_BELOW_LABEL)))
                    .flex()
                    .flex_col()
                    .children(lines),
            )
            .a11y_state(true, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_rows_cycle_through_the_web_widths() {
        assert_eq!(list_width(0), 0.62);
        assert_eq!(list_width(8), 0.80);
        assert_eq!(list_width(9), 0.62);
    }

    #[test]
    fn a_letter_gains_lines_as_it_narrows() {
        assert_eq!(letter_lines(700.0).len(), 4);
        assert_eq!(letter_lines(500.0).len(), 5);
        assert_eq!(letter_lines(280.0).len(), 6);
        assert_eq!(letter_lines(700.0)[1].width, 558.0);
        assert_eq!(letter_lines(700.0)[0].width, 77.0);
    }

    #[test]
    fn the_highlight_crosses_then_rests() {
        let ms = Duration::from_millis;
        assert_eq!(tide(ms(60), ms(65)), None);
        assert_eq!(tide(ms(65), ms(65)), Some(0.0));
        assert!(tide(ms(900), ms(65)).is_some_and(|at| at > 0.5));
        assert_eq!(tide(ms(2000), ms(65)), None);
        assert!(tide(ms(2700), ms(65)).is_some());
    }
}
