use crate::face::{Face, FaceExt as _};
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, transparent_black,
};

use crate::icons::{Icon, IconName};
use crate::text::tabular;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, LABEL_H, RADIUS_CONTROL};

const HEIGHT: f32 = LABEL_H;
const PAD_X: f32 = 7.0;
const GAP: f32 = 5.0;
const FONT: f32 = 12.0;
const LINE: f32 = 16.0;
const DOT: f32 = 6.0;
const GLYPH: f32 = 12.0;
const LABEL_MAX: f32 = 140.0;
const LOCATION_MAX: f32 = 150.0;

pub fn collection_color(key: Option<&str>) -> ColorToken {
    match key {
        Some("pine") => ColorToken::Pine500,
        Some("brass") => ColorToken::Brass600,
        Some("info") => ColorToken::Info500,
        Some("warning") => ColorToken::Warning500,
        Some("danger") => ColorToken::Danger500,
        _ => ColorToken::FgFaint,
    }
}

fn shell(theme: &Theme) -> gpui_kit::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(GAP))
        .h(px(HEIGHT))
        .px(px(PAD_X))
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(FONT_SANS.name)
        .text_size(px(FONT * FONT_SANS.size_adjust))
        .font_weight(FontWeight(550.0))
        .line_height(px(LINE))
        .text_color(theme.color(ColorToken::FgMuted))
}

fn name(text: SharedString) -> gpui_kit::Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .text_ellipsis()
        .child(text)
}

#[derive(IntoElement)]
pub struct LabelChip {
    id: ElementId,
    name: SharedString,
    described: SharedString,
    color: ColorToken,
    partial: bool,
    theme: Option<Theme>,
}

impl LabelChip {
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        described: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            described: described.into(),
            color: ColorToken::FgFaint,
            partial: false,
            theme: None,
        }
    }

    pub fn color(mut self, color: ColorToken) -> Self {
        self.color = color;
        self
    }

    pub fn partial(mut self, partial: bool) -> Self {
        self.partial = partial;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for LabelChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        shell(&theme)
            .id(self.id)
            .flex_shrink(1.0)
            .max_w(px(LABEL_MAX))
            .text_color(theme.color(ColorToken::Fg))
            .map(|el| {
                if self.partial {
                    el.rounded(px(RADIUS_CONTROL))
                        .border_1()
                        .border_dashed()
                        .border_color(theme.color(ColorToken::BorderStrong))
                } else {
                    el.face(Face::new(theme.color(ColorToken::BgSunken)))
                }
            })
            .role(Role::Group)
            .aria_label(self.described)
            .child(
                div()
                    .flex_none()
                    .size(px(DOT))
                    .rounded_full()
                    .bg(theme.color(self.color)),
            )
            .child(name(self.name))
    }
}

#[derive(IntoElement)]
pub struct LocationChip {
    id: ElementId,
    icon: IconName,
    name: SharedString,
    described: SharedString,
    theme: Option<Theme>,
}

impl LocationChip {
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        name: impl Into<SharedString>,
        described: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            name: name.into(),
            described: described.into(),
            theme: None,
        }
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for LocationChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        shell(&theme)
            .id(self.id)
            .flex_shrink(1.0)
            .max_w(px(LOCATION_MAX))
            .face(Face::new(transparent_black()).edge(theme.color(ColorToken::BorderStrong)))
            .role(Role::Group)
            .aria_label(self.described)
            .child(
                Icon::hidden(self.icon)
                    .size(GLYPH)
                    .color(theme.color(ColorToken::FgMuted)),
            )
            .child(name(self.name))
    }
}

#[derive(IntoElement)]
pub struct MoreChip {
    id: ElementId,
    count: usize,
    described: SharedString,
    theme: Option<Theme>,
}

impl MoreChip {
    pub fn new(id: impl Into<ElementId>, count: usize, described: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            count,
            described: described.into(),
            theme: None,
        }
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for MoreChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        shell(&theme)
            .id(self.id)
            .face(Face::new(theme.color(ColorToken::BgSunken)))
            .font_features(tabular())
            .role(Role::Group)
            .aria_label(self.described)
            .child(format!("+{}", self.count))
    }
}

#[derive(IntoElement)]
pub struct CountPill {
    id: ElementId,
    text: SharedString,
    described: SharedString,
    strong: bool,
    theme: Option<Theme>,
}

impl CountPill {
    pub fn new(
        id: impl Into<ElementId>,
        text: impl Into<SharedString>,
        described: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            described: described.into(),
            strong: false,
            theme: None,
        }
    }

    pub fn strong(mut self, strong: bool) -> Self {
        self.strong = strong;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for CountPill {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let (bg, fg, glyph) = if self.strong {
            (
                ColorToken::Pine100,
                ColorToken::Pine700,
                ColorToken::Pine600,
            )
        } else {
            (
                ColorToken::BgSunken,
                ColorToken::FgMuted,
                ColorToken::FgMuted,
            )
        };
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(3.0))
            .h(px(HEIGHT))
            .pl(px(5.0))
            .pr(px(6.0))
            .face(Face::new(theme.color(bg)))
            .text_color(theme.color(fg))
            .font_family(FONT_SANS.name)
            .font_features(tabular())
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .line_height(px(LINE))
            .font_weight(FontWeight(550.0))
            .role(Role::Group)
            .aria_label(self.described)
            .child(
                Icon::hidden(IconName::Thread)
                    .size(GLYPH)
                    .color(theme.color(glyph)),
            )
            .child(self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collection_colours_follow_the_web_palette_and_fall_back_to_ink() {
        assert_eq!(collection_color(Some("pine")), ColorToken::Pine500);
        assert_eq!(collection_color(Some("brass")), ColorToken::Brass600);
        assert_eq!(collection_color(Some("danger")), ColorToken::Danger500);
        assert_eq!(collection_color(Some("mauve")), ColorToken::FgFaint);
        assert_eq!(collection_color(None), ColorToken::FgFaint);
    }
}
