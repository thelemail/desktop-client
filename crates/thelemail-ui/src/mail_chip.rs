use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, point,
};

use crate::icons::{Icon, IconName};
use crate::text::tabular;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_PILL};

const HEIGHT: f32 = 18.0;
const RADIUS: f32 = 5.0;
const PAD_X: f32 = 6.0;
const GAP: f32 = 4.0;
const FONT: f32 = 11.0;
const DOT: f32 = 6.0;
const GLYPH: f32 = 12.0;
const LABEL_MAX: f32 = 140.0;
const LOCATION_MAX: f32 = 150.0;
const COUNT_HEIGHT: f32 = 16.0;
const COUNT_FONT: f32 = 10.5;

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
        .rounded(px(RADIUS))
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(FONT_SANS.name)
        .text_size(px(FONT * FONT_SANS.size_adjust))
        .font_weight(FontWeight(500.0))
        .line_height(px(HEIGHT))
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
            .border_1()
            .text_color(theme.color(ColorToken::Fg))
            .map(|el| {
                if self.partial {
                    el.border_dashed()
                        .border_color(theme.color(ColorToken::BorderStrong))
                } else {
                    el.bg(theme.color(ColorToken::NeutralFill))
                        .border_color(theme.color(ColorToken::BorderSoft))
                }
            })
            .role(Role::Group)
            .aria_label(self.described)
            .child(
                div()
                    .flex_none()
                    .size(px(DOT))
                    .rounded(px(2.0))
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
            .shadow(vec![BoxShadow {
                color: theme.color(ColorToken::BorderStrong),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(0.0),
                spread_radius: px(1.0),
                inset: true,
            }])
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
            .bg(theme.color(ColorToken::BgSunken))
            .font_family(FONT_MONO.name)
            .text_size(px(FONT * FONT_MONO.size_adjust))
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
                ColorToken::BorderStrong,
                ColorToken::FgMuted,
                ColorToken::FgFaint,
            )
        };
        div()
            .id(self.id)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(3.0))
            .h(px(COUNT_HEIGHT))
            .pl(px(5.0))
            .pr(px(6.0))
            .rounded(px(RADIUS_PILL))
            .bg(theme.color(bg))
            .text_color(theme.color(fg))
            .font_family(FONT_MONO.name)
            .font_features(tabular())
            .text_size(px(COUNT_FONT * FONT_MONO.size_adjust))
            .font_weight(FontWeight(600.0))
            .role(Role::Group)
            .aria_label(self.described)
            .child(
                Icon::hidden(IconName::Messages)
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
