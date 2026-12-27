use crate::zoom::px;
use gpui_kit::{
    Div, ExternalPaths, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    Styled as _, div,
};

use crate::face::{Face, FaceExt as _};
use crate::theme::Theme;
use crate::tokens::{ColorToken, FONT_SANS};

const TINT: f32 = 0.12;
const DASH: f32 = 2.0;
const FONT: f32 = 18.0;
const INSET: f32 = 6.0;

pub fn drop_overlay(
    group: impl Into<SharedString>,
    label: impl Into<SharedString>,
    theme: Theme,
) -> Div {
    div()
        .absolute()
        .top(px(INSET))
        .left(px(INSET))
        .right(px(INSET))
        .bottom(px(INSET))
        .invisible()
        .flex()
        .items_center()
        .justify_center()
        .face(
            Face::new(theme.color(ColorToken::Primary).opacity(TINT))
                .edge_width(theme.color(ColorToken::Primary), DASH)
                .dashed(),
        )
        .text_color(theme.color(ColorToken::Primary))
        .font_family(FONT_SANS.name)
        .text_size(px(FONT * FONT_SANS.size_adjust))
        .font_weight(FontWeight::MEDIUM)
        .group_drag_over::<ExternalPaths>(group, |s| s.visible())
        .child(label.into())
}
