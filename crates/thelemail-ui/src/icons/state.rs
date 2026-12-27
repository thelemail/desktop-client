use gpui_kit::{App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, div};

use super::{IconName, SIZE_DEFAULT, Tint, checked_size, glyph};
use crate::motion::{BASE, EASE, Spec, animate};
use crate::tokens::ColorToken;

const CROSSFADE: Spec = Spec::new(BASE, EASE);

#[derive(IntoElement)]
pub struct StateIcon {
    id: ElementId,
    icon: IconName,
    active_icon: IconName,
    active: bool,
    size: f32,
    tint: Tint,
}

impl StateIcon {
    pub fn new(id: impl Into<ElementId>, icon: IconName, active_icon: IconName) -> Self {
        Self {
            id: id.into(),
            icon,
            active_icon,
            active: false,
            size: SIZE_DEFAULT,
            tint: Tint::Token(ColorToken::Fg),
        }
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, tint: impl Into<Tint>) -> Self {
        self.tint = tint.into();
        self
    }
}

impl RenderOnce for StateIcon {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = checked_size(self.size);
        let color = self.tint.resolve(cx);
        let on = animate(
            self.id,
            if self.active { 1.0 } else { 0.0 },
            CROSSFADE,
            window,
            cx,
        )
        .value
        .clamp(0.0, 1.0);
        let layer = |icon, alpha| {
            glyph(icon, size, color.opacity(alpha))
                .absolute()
                .top_0()
                .left_0()
        };
        div()
            .flex_none()
            .relative()
            .size(size)
            .child(layer(self.icon, 1.0 - on))
            .child(layer(self.active_icon, on))
    }
}
