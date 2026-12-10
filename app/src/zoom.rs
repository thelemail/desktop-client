use gpui_kit::App;
use thelemail_ui::zoom;

use crate::services::Services;

pub fn init(cx: &mut App) {
    let saved = cx.global::<Services>().core().settings().current().zoom;
    zoom::apply(saved.unwrap_or(zoom::ACTUAL), cx);
}

pub fn set(percent: u16, cx: &mut App) {
    if !zoom::apply(percent, cx) {
        return;
    }
    let level = zoom::level();
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let stored = (level != zoom::ACTUAL).then_some(level);
    if core.settings().edit(|s| s.zoom = stored) {
        services.runtime().spawn_blocking(move || {
            if let Err(err) = core.settings().save() {
                tracing::warn!("zoom: saving the level failed: {err}");
            }
        });
    }
}

pub fn step(inward: bool, cx: &mut App) {
    set(zoom::step(zoom::level(), inward), cx);
}
