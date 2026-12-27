use gpui_kit::{App, Hsla, IntoElement, ParentElement, RenderOnce, Styled, Window, div};

use crate::face::{Face, FaceExt as _};
use crate::icons::{IconName, glyph};
use crate::zoom::px;

#[derive(IntoElement)]
pub struct IconTile {
    icon: IconName,
    size: f32,
    glyph: f32,
    fill: Hsla,
    ink: Hsla,
}

impl IconTile {
    pub fn new(icon: IconName, size: f32, glyph: f32, fill: Hsla, ink: Hsla) -> Self {
        Self {
            icon,
            size,
            glyph,
            fill,
            ink,
        }
    }
}

impl RenderOnce for IconTile {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex_none()
            .size(px(self.size))
            .flex()
            .items_center()
            .justify_center()
            .face(Face::new(self.fill))
            .child(glyph(self.icon, px(self.glyph), self.ink))
    }
}
