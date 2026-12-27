use std::fmt::Write;
use std::time::Duration;

use gpui_kit::{App, ElementId, Hsla, IntoElement, RenderOnce, Styled, Window, svg};

use crate::zoom::px;

const PERIOD: Duration = Duration::from_millis(1500);
const STEPS: u16 = 90;
const PETALS: usize = 6;
const PREFIX: &str = "rosette/";
const HALF: [f32; 19] = [
    0.0, 0.018, 0.069, 0.15, 0.253, 0.37, 0.491, 0.608, 0.714, 0.804, 0.875, 0.927, 0.961, 0.982,
    0.993, 0.998, 1.0, 1.0, 1.0,
];
const CYCLE: usize = (HALF.len() - 1) * 2;

#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: f32,
    color: Hsla,
}

impl Spinner {
    pub fn new(id: impl Into<ElementId>, size: f32, color: Hsla) -> Self {
        Self {
            id: id.into(),
            size,
            color,
        }
    }
}

fn step(elapsed: Duration) -> u16 {
    let turn = (elapsed.as_secs_f64() / PERIOD.as_secs_f64()).fract();
    (turn * f64::from(STEPS)) as u16
}

fn curl(at: f32) -> f32 {
    let point = |i: usize| {
        let i = i % CYCLE;
        HALF[if i < HALF.len() { i } else { CYCLE - i }]
    };
    let low = at.floor();
    let from = point(low as usize);
    from + (point(low as usize + 1) - from) * (at - low)
}

fn petal(curl: f32) -> String {
    let base = 8.4 + 0.96 * curl;
    let shoulder = 9.048 + 0.787 * curl;
    let waist = 6.7 + curl;
    let tip = 1.3 + 2.9 * curl;
    let neck = tip + 1.7;
    format!(
        "M12 9.5C{base} {waist} {shoulder} {neck} 12 {tip}C{} {neck} {} {waist} 12 9.5Z",
        24.0 - shoulder,
        24.0 - base
    )
}

fn drawing(step: u16) -> String {
    let mut out = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">"#,
    );
    let turn = f32::from(step) / f32::from(STEPS) * CYCLE as f32;
    for i in 0..PETALS {
        let curl = curl((PETALS - i) as f32 * PETALS as f32 + turn);
        let _ = write!(
            out,
            r#"<path transform="rotate({} 12 12)" d="{}" opacity="{}"/>"#,
            i * 360 / PETALS,
            petal(curl),
            1.0 - 0.71 * curl
        );
    }
    out.push_str(r#"<circle cx="12" cy="12" r="1.32"/></svg>"#);
    out
}

pub(crate) fn asset(path: &str) -> Option<Vec<u8>> {
    let step = path
        .strip_prefix(PREFIX)?
        .strip_suffix(".svg")?
        .parse()
        .ok()
        .filter(|step| *step < STEPS)?;
    Some(drawing(step).into_bytes())
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let now = cx.background_executor().now();
        let started = *window.use_keyed_state(self.id, cx, |_, _| now).read(cx);
        let step = if cx.reduce_motion() {
            0
        } else {
            window.request_animation_frame();
            step(now.saturating_duration_since(started))
        };
        svg()
            .path(format!("{PREFIX}{step}.svg"))
            .flex_none()
            .size(px(self.size))
            .text_color(self.color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_period_is_one_full_cycle() {
        assert_eq!(step(Duration::ZERO), 0);
        assert_eq!(step(PERIOD / 2), STEPS / 2);
        assert_eq!(step(PERIOD), 0);
    }

    #[test]
    fn petals_open_and_close_around_the_cycle() {
        assert_eq!(curl(0.0), 0.0);
        assert_eq!(curl(18.0), 1.0);
        assert!((curl(9.0) - curl(27.0)).abs() < 1e-6);
        assert_eq!(curl(36.0), 0.0);
    }

    #[test]
    fn frames_outside_the_cycle_do_not_exist() {
        assert!(asset("rosette/0.svg").is_some());
        assert!(asset("rosette/90.svg").is_none());
        assert!(asset("icons/0.svg").is_none());
    }
}
