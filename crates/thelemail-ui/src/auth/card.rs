use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Text, Window, div,
};

use crate::motion::{CARD_IN, Moving as _};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS, ShadowToken};

pub const CARD_WIDTH: f32 = 480.0;
pub const WIDE_CARD_WIDTH: f32 = 800.0;
const RADIUS: f32 = 20.0;
const PADDING: f32 = 40.0;
const GAP: f32 = 20.0;
const TITLE: f32 = 28.0;
const EYEBROW: f32 = 11.0;
const LEDE: f32 = 15.0;
const LEDE_WIDTH: f32 = 352.0;
const WIDE_LEDE_WIDTH: f32 = 432.0;

#[derive(IntoElement)]
pub struct AuthCard {
    id: ElementId,
    eyebrow: Option<SharedString>,
    title: SharedString,
    lede: Option<AnyElement>,
    children: Vec<AnyElement>,
    wide: bool,
    theme: Option<Theme>,
}

impl AuthCard {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            eyebrow: None,
            title: title.into(),
            lede: None,
            children: Vec::new(),
            wide: false,
            theme: None,
        }
    }

    pub fn eyebrow(mut self, eyebrow: impl Into<SharedString>) -> Self {
        self.eyebrow = Some(eyebrow.into());
        self
    }

    pub fn lede(mut self, lede: impl Into<SharedString>) -> Self {
        self.lede = Some(Text::new("lede".into(), lede.into()).into_any_element());
        self
    }

    pub fn lede_content(mut self, lede: impl IntoElement) -> Self {
        self.lede = Some(lede.into_any_element());
        self
    }

    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl ParentElement for AuthCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for AuthCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let look = CARD_IN.sample(self.id.clone(), true, window, cx);
        let (width, lede_width) = if self.wide {
            (WIDE_CARD_WIDTH, WIDE_LEDE_WIDTH)
        } else {
            (CARD_WIDTH, LEDE_WIDTH)
        };
        let head = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .mb(px(4.0))
            .when_some(self.eyebrow, |el, eyebrow| {
                el.child(
                    div()
                        .font_family(FONT_MONO.name)
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(EYEBROW * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new("eyebrow".into(), eyebrow.to_uppercase().into())),
                )
            })
            .child(
                div()
                    .id("title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(self.title.clone())
                    .font_family(FONT_SANS.name)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(TITLE * FONT_SANS.size_adjust))
                    .line_height(px(TITLE * 1.15))
                    .text_color(theme.color(ColorToken::FgStrong))
                    .text_center()
                    .child(self.title),
            )
            .when_some(self.lede, |el, lede| {
                el.child(
                    div()
                        .max_w(px(lede_width))
                        .text_size(px(LEDE * FONT_SANS.size_adjust))
                        .line_height(px(LEDE * 1.5))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .text_center()
                        .child(lede),
                )
            });
        div()
            .id(self.id)
            .w(px(width))
            .max_w_full()
            .look(&look)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GAP))
                    .p(px(PADDING))
                    .bg(theme.color(ColorToken::Surface))
                    .border_1()
                    .border_color(theme.color(ColorToken::Border))
                    .rounded(px(RADIUS))
                    .shadow(theme.shadow(ShadowToken::Lg))
                    .child(head)
                    .children(self.children),
            )
    }
}
