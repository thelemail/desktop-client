use crate::zoom::px;
use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, svg,
};

use crate::theme::{ActiveTokens, Appearance, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const LOGO_MARK: &str = "brand/logo-mark.svg";
const LOGO_TYPE: &str = "brand/logo-type.svg";
const SYMBOL: &str = "brand/symbol.svg";
const SYMBOL_SMALL: &str = "brand/symbol-small.svg";

const FILES: [(&str, &[u8]); 4] = [
    (LOGO_MARK, include_bytes!("../assets/brand/logo-mark.svg")),
    (LOGO_TYPE, include_bytes!("../assets/brand/logo-type.svg")),
    (SYMBOL, include_bytes!("../assets/brand/symbol.svg")),
    (
        SYMBOL_SMALL,
        include_bytes!("../assets/brand/symbol-small.svg"),
    ),
];

const LOGO_ASPECT: f32 = 869.2 / 100.0;
const LOGO_HEIGHT: f32 = 16.0;
const SYMBOL_ASPECT: f32 = 120.0 / 100.0;
const SYMBOL_SMALL_BELOW: f32 = 24.0;
const MARK_SIZE: f32 = 32.0;
const NAME: &str = "Thelemail";
const WORDMARK_SIZE: f32 = 13.5;
const WORDMARK_LARGE: f32 = 18.0;
const WORDMARK_WEIGHT: f32 = 680.0;
const WORDMARK_TRACKING: f32 = 0.22;

pub(crate) fn asset(path: &str) -> Option<&'static [u8]> {
    FILES
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, bytes)| *bytes)
}

pub(crate) fn paths() -> impl Iterator<Item = &'static str> {
    FILES.iter().map(|(name, _)| *name)
}

#[derive(IntoElement)]
pub struct Logo {
    id: ElementId,
    height: f32,
    theme: Option<Theme>,
}

impl Logo {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            height: LOGO_HEIGHT,
            theme: None,
        }
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for Logo {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let w = px(self.height * LOGO_ASPECT);
        let h = px(self.height);
        let layer = |path: &'static str, token: ColorToken| {
            svg()
                .path(path)
                .absolute()
                .top_0()
                .left_0()
                .w(w)
                .h(h)
                .text_color(theme.color(token))
        };
        div()
            .id(self.id)
            .role(Role::Image)
            .aria_label(NAME)
            .flex_none()
            .relative()
            .w(w)
            .h(h)
            .child(layer(
                LOGO_MARK,
                match theme.appearance {
                    Appearance::Dark => ColorToken::Primary,
                    Appearance::Light => ColorToken::LogoMark,
                },
            ))
            .child(layer(LOGO_TYPE, ColorToken::LogoType))
    }
}

fn symbol(size: f32) -> (&'static str, f32) {
    if size < SYMBOL_SMALL_BELOW {
        (SYMBOL_SMALL, 1.0)
    } else {
        (SYMBOL, SYMBOL_ASPECT)
    }
}

#[derive(IntoElement)]
pub struct Mark {
    id: ElementId,
    size: f32,
    color: ColorToken,
    theme: Option<Theme>,
}

impl Mark {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: MARK_SIZE,
            color: ColorToken::LogoMark,
            theme: None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn color(mut self, color: ColorToken) -> Self {
        self.color = color;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for Mark {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let (path, aspect) = symbol(self.size);
        svg()
            .path(path)
            .id(self.id)
            .role(Role::Image)
            .aria_label(NAME)
            .flex_none()
            .w(px(self.size * aspect))
            .h(px(self.size))
            .text_color(theme.color(self.color))
    }
}

#[derive(IntoElement)]
pub struct Wordmark {
    id: ElementId,
    large: bool,
    color: ColorToken,
    theme: Option<Theme>,
}

impl Wordmark {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            large: false,
            color: ColorToken::FgStrong,
            theme: None,
        }
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn color(mut self, color: ColorToken) -> Self {
        self.color = color;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

pub fn glyphs(text: &str) -> Vec<SharedString> {
    text.to_uppercase()
        .chars()
        .map(|c| SharedString::from(c.to_string()))
        .collect()
}

impl RenderOnce for Wordmark {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let size = if self.large {
            WORDMARK_LARGE
        } else {
            WORDMARK_SIZE
        };
        let track = px(size * WORDMARK_TRACKING);
        div()
            .id(self.id)
            .role(Role::Label)
            .aria_label(NAME)
            .flex_none()
            .flex()
            .gap(track)
            .pr(track)
            .font_family(FONT_SANS.name)
            .text_size(px(size * FONT_SANS.size_adjust))
            .font_weight(FontWeight(WORDMARK_WEIGHT))
            .line_height(px(size))
            .whitespace_nowrap()
            .text_color(theme.color(self.color))
            .children(glyphs(NAME))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_brand_file_is_served() {
        for path in paths() {
            let bytes = asset(path).expect(path);
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        assert!(asset("brand/missing.svg").is_none());
    }

    #[test]
    fn the_small_drawing_is_used_below_24px_and_the_master_from_24px() {
        assert_eq!(symbol(16.0), (SYMBOL_SMALL, 1.0));
        assert_eq!(symbol(23.0), (SYMBOL_SMALL, 1.0));
        assert_eq!(symbol(24.0), (SYMBOL, SYMBOL_ASPECT));
        assert_eq!(symbol(48.0), (SYMBOL, SYMBOL_ASPECT));
    }

    #[test]
    fn the_wordmark_is_set_in_capitals_one_glyph_each() {
        let g = glyphs(NAME);
        assert_eq!(g.len(), 9);
        assert_eq!(g.concat(), "THELEMAIL");
    }
}
