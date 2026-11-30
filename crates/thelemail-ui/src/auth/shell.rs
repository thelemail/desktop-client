use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, BoxShadow, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, point, px,
};

use crate::brand::Logo;
use crate::feedback::Link;
use crate::theme::{ActiveTokens, Appearance, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const TOPBAR: f32 = 72.0;
const TOPBAR_PAD: f32 = 32.0;
const LOGO: f32 = 18.0;
const SWITCH_GAP: f32 = 12.0;
const SWITCH_FONT: f32 = 14.0;
const GUTTER: f32 = 16.0;
const STAGE_GAP: f32 = 16.0;
const STAGE_TOP_MIN: f32 = 24.0;
const STAGE_TOP_SHARE: f32 = 0.12;
const STAGE_TOP_MAX: f32 = 128.0;
const STAGE_BOTTOM: f32 = 48.0;
const FOOT_FONT: f32 = 12.5;
const FOOT_GAP: f32 = 16.0;
const FOOT_BOTTOM: f32 = 20.0;
pub const TERMS_URL: &str = "https://thelemail.com/terms";
pub const PRIVACY_URL: &str = "https://thelemail.com/privacy";

struct Glow {
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    color: ColorToken,
    light: f32,
    dark: f32,
}

const GLOWS: [Glow; 2] = [
    Glow {
        width: 900.0,
        height: 520.0,
        x: 0.12,
        y: -0.10,
        color: ColorToken::Pine500,
        light: 0.16,
        dark: 0.14,
    },
    Glow {
        width: 800.0,
        height: 520.0,
        x: 1.0,
        y: 1.10,
        color: ColorToken::Brass500,
        light: 0.13,
        dark: 0.08,
    },
];

pub fn stage_top(viewport_height: f32) -> f32 {
    (viewport_height * STAGE_TOP_SHARE).clamp(STAGE_TOP_MIN, STAGE_TOP_MAX)
}

fn glow(glow: &Glow, theme: &Theme, width: f32, height: f32) -> impl IntoElement {
    let alpha = match theme.appearance {
        Appearance::Light => glow.light,
        Appearance::Dark => glow.dark,
    };
    let color: Hsla = theme.color(glow.color).opacity(alpha);
    let core_w = glow.width * 0.4;
    let core_h = glow.height * 0.4;
    let cx = width * glow.x;
    let cy = height * glow.y;
    div()
        .absolute()
        .left(px(cx - core_w / 2.0))
        .top(px(cy - core_h / 2.0))
        .w(px(core_w))
        .h(px(core_h))
        .rounded_full()
        .shadow(vec![BoxShadow {
            color,
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(glow.width * 0.3),
            spread_radius: px(0.0),
            inset: false,
        }])
}

#[derive(IntoElement)]
pub struct AuthShell {
    id: ElementId,
    switch: Option<(SharedString, AnyElement)>,
    language: Option<AnyElement>,
    children: Vec<AnyElement>,
    overlays: Vec<AnyElement>,
    theme: Option<Theme>,
}

impl AuthShell {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            switch: None,
            language: None,
            children: Vec::new(),
            overlays: Vec::new(),
            theme: None,
        }
    }

    pub fn switch(mut self, lead: impl Into<SharedString>, action: impl IntoElement) -> Self {
        self.switch = Some((lead.into(), action.into_any_element()));
        self
    }

    pub fn language(mut self, picker: impl IntoElement) -> Self {
        self.language = Some(picker.into_any_element());
        self
    }

    pub fn overlay(mut self, overlay: impl IntoElement) -> Self {
        self.overlays.push(overlay.into_any_element());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn child_id(&self, name: &'static str) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }
}

impl ParentElement for AuthShell {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

fn external(url: &'static str) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) {
    move |_, _, cx| cx.open_url(url)
}

impl RenderOnce for AuthShell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let terms_id = self.child_id("terms");
        let privacy_id = self.child_id("privacy");
        let scroll_id = self.child_id("scroll");
        let topbar = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(GUTTER))
            .min_h(px(TOPBAR))
            .px(px(TOPBAR_PAD))
            .child(Logo::new(self.child_id("logo")).height(LOGO).theme(theme))
            .when_some(self.switch, |bar, (lead, action)| {
                bar.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SWITCH_GAP))
                        .font_family(FONT_SANS.name)
                        .text_size(px(SWITCH_FONT * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(lead)
                        .child(action),
                )
            });
        let stage = div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .gap(px(STAGE_GAP))
            .pt(px(stage_top(height)))
            .px(px(GUTTER))
            .pb(px(STAGE_BOTTOM))
            .children(self.children);
        let foot = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_x(px(FOOT_GAP))
            .gap_y(px(4.0))
            .px(px(GUTTER))
            .pb(px(FOOT_BOTTOM))
            .text_size(px(FOOT_FONT * FONT_SANS.size_adjust))
            .child(
                Link::new(terms_id, thelemail_i18n::m::auth_foot_terms())
                    .muted()
                    .theme(theme)
                    .on_click(external(TERMS_URL)),
            )
            .child(
                Link::new(privacy_id, thelemail_i18n::m::auth_foot_privacy())
                    .muted()
                    .theme(theme)
                    .on_click(external(PRIVACY_URL)),
            )
            .children(self.language);
        div()
            .id(self.id.clone())
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.color(ColorToken::Bg))
            .children(GLOWS.iter().map(|g| glow(g, &theme, width, height)))
            .child(
                div()
                    .id(scroll_id)
                    .absolute()
                    .inset_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_h(px(height))
                            .child(topbar)
                            .child(stage)
                            .child(foot),
                    ),
            )
            .children(self.overlays)
    }
}

#[cfg(test)]
mod tests {
    use super::stage_top;

    #[test]
    fn the_stage_top_follows_the_web_clamp() {
        assert_eq!(stage_top(100.0), 24.0);
        assert!((stage_top(600.0) - 72.0).abs() < f32::EPSILON);
        assert_eq!(stage_top(2000.0), 128.0);
    }
}
