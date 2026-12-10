use std::cell::Cell;

use gpui_kit::component::Theme as KitTheme;
use gpui_kit::{App, Pixels};

pub const STEPS: [u16; 9] = [75, 80, 90, 100, 110, 125, 150, 175, 200];
pub const ACTUAL: u16 = 100;
const BASE_FONT: f32 = 16.0;
const BASE_MONO: f32 = 13.0;

thread_local! {
    static FACTOR: Cell<f32> = const { Cell::new(1.0) };
}

pub fn px(value: f32) -> Pixels {
    gpui_kit::px(value * factor())
}

pub fn unzoom(value: Pixels) -> f32 {
    f32::from(value) / factor()
}

pub fn factor() -> f32 {
    FACTOR.with(Cell::get)
}

pub fn level() -> u16 {
    (factor() * 100.0).round() as u16
}

pub fn snap(percent: u16) -> u16 {
    STEPS
        .into_iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(ACTUAL)
}

pub fn step(current: u16, inward: bool) -> u16 {
    let current = snap(current);
    let at = STEPS.iter().position(|s| *s == current).unwrap_or(3);
    if inward {
        STEPS[(at + 1).min(STEPS.len() - 1)]
    } else {
        STEPS[at.saturating_sub(1)]
    }
}

pub fn apply(percent: u16, cx: &mut App) -> bool {
    let next = f32::from(snap(percent)) / 100.0;
    if (factor() - next).abs() < f32::EPSILON {
        return false;
    }
    FACTOR.with(|f| f.set(next));
    if cx.has_global::<KitTheme>() {
        KitTheme::update(cx, size_kit);
    }
    cx.refresh_windows();
    true
}

pub fn size_kit(kit: &mut KitTheme) {
    kit.font_size = gpui_kit::px(BASE_FONT * factor());
    kit.mono_font_size = gpui_kit::px(BASE_MONO * factor());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_walk_the_ladder_and_stop_at_the_ends() {
        assert_eq!(step(100, true), 110);
        assert_eq!(step(100, false), 90);
        assert_eq!(step(200, true), 200);
        assert_eq!(step(75, false), 75);
    }

    #[test]
    fn odd_values_snap_to_the_nearest_step() {
        assert_eq!(snap(103), 100);
        assert_eq!(snap(140), 150);
        assert_eq!(snap(0), 75);
        assert_eq!(snap(999), 200);
    }
}
