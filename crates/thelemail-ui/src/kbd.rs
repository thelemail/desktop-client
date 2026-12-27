use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    relative,
};

use crate::face::{Face, FaceExt as _};
use crate::text::TextTokens as _;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;
use crate::zoom::px;

const FONT: f32 = 11.0;
const PAD_X: f32 = 6.0;
const PAD_Y: f32 = 3.0;

#[derive(IntoElement)]
pub struct Kbd {
    keys: SharedString,
    theme: Option<Theme>,
}

impl Kbd {
    pub fn new(keys: impl Into<SharedString>) -> Self {
        Self {
            keys: keys.into(),
            theme: None,
        }
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for Kbd {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        div()
            .flex_none()
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .face(
                Face::new(theme.color(ColorToken::Surface))
                    .edge(theme.color(ColorToken::BorderSoft)),
            )
            .text_color(theme.color(ColorToken::FgMuted))
            .code(FONT)
            .font_weight(FontWeight::MEDIUM)
            .line_height(relative(1.0))
            .whitespace_nowrap()
            .child(self.keys)
    }
}
