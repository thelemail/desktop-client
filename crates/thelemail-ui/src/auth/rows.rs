use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Text, Window, div, relative,
};

use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS};

const ROW_FONT: f32 = 13.0;
const SWITCH_FONT: f32 = 14.0;
const ADDRESS_FONT: f32 = 13.0;
const ADDRESS_ACTION: f32 = 12.5;
const ADDRESS_BELOW: f32 = 13.0;
const FACTS_ABOVE: f32 = 14.0;

fn muted(font: f32, theme: &Theme) -> gpui_kit::Div {
    div()
        .font_family(FONT_SANS.name)
        .text_size(px(font * FONT_SANS.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
}

pub fn link_row(theme: &Theme) -> gpui_kit::Div {
    muted(ROW_FONT, theme)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_x(px(16.0))
        .gap_y(px(5.0))
}

pub fn switch_row(
    lead: impl Into<SharedString>,
    action: impl IntoElement,
    theme: &Theme,
) -> gpui_kit::Div {
    muted(SWITCH_FONT, theme)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_x(px(6.0))
        .child(Text::new("switch-lead".into(), lead.into()))
        .child(action)
}

pub fn facts(theme: &Theme) -> gpui_kit::Div {
    muted(ROW_FONT, theme)
        .flex()
        .flex_col()
        .items_start()
        .gap(px(8.0))
        .pt(px(FACTS_ABOVE))
        .border_t_1()
        .border_color(theme.color(ColorToken::Border))
        .line_height(relative(1.5))
}

#[derive(IntoElement)]
pub struct AddressRow {
    address: SharedString,
    action: Option<AnyElement>,
    theme: Option<Theme>,
}

impl AddressRow {
    pub fn new(address: impl Into<SharedString>) -> Self {
        Self {
            address: address.into(),
            action: None,
            theme: None,
        }
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for AddressRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        div()
            .id("address-row")
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .min_h(px(38.0))
            .pb(px(ADDRESS_BELOW))
            .border_b_1()
            .border_color(theme.color(ColorToken::Border))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(FONT_MONO.name)
                    .text_size(px(ADDRESS_FONT * FONT_MONO.size_adjust))
                    .text_color(theme.color(ColorToken::FgStrong))
                    .child(Text::new("address".into(), self.address)),
            )
            .when_some(self.action, |el, action| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(px(ADDRESS_ACTION * FONT_SANS.size_adjust))
                        .child(action),
                )
            })
    }
}
