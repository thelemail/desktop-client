use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Text, Window, div,
};

use super::scene::Riverbank;
use crate::brand::Logo;
use crate::feedback::Link;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const TOPBAR: f32 = 56.0;
const PAD_SHARE: f32 = 0.04;
const PAD_MIN: f32 = 24.0;
const PAD_MAX: f32 = 56.0;
const LOGO: f32 = 154.0 * 100.0 / 869.2;
const SWITCH_GAP: f32 = 11.0;
const SWITCH_FONT: f32 = 14.0;
const GAP: f32 = 24.0;
const ABOVE: f32 = 30.0;
const BELOW: f32 = 34.0;
const FOOT: f32 = 56.0;
const FOOT_FONT: f32 = 12.5;
const FOOT_GAP: f32 = 20.0;
const TOOLS_GAP: f32 = 4.0;
pub const TERMS_URL: &str = "https://thelemail.com/terms";
pub const PRIVACY_URL: &str = "https://thelemail.com/privacy";

fn side_pad(width: f32) -> f32 {
    (width * PAD_SHARE).clamp(PAD_MIN, PAD_MAX)
}

#[derive(IntoElement)]
pub struct AuthShell {
    id: ElementId,
    view: SharedString,
    switch: Option<(SharedString, AnyElement)>,
    strip: Option<AnyElement>,
    tools: Vec<AnyElement>,
    children: Vec<AnyElement>,
    overlays: Vec<AnyElement>,
    theme: Option<Theme>,
}

impl AuthShell {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            view: SharedString::new_static("scroll"),
            switch: None,
            strip: None,
            tools: Vec::new(),
            children: Vec::new(),
            overlays: Vec::new(),
            theme: None,
        }
    }

    pub fn view(mut self, view: impl Into<SharedString>) -> Self {
        self.view = view.into();
        self
    }

    pub fn switch(mut self, lead: impl Into<SharedString>, action: impl IntoElement) -> Self {
        self.switch = Some((lead.into(), action.into_any_element()));
        self
    }

    pub fn strip(mut self, strip: impl IntoElement) -> Self {
        self.strip = Some(strip.into_any_element());
        self
    }

    pub fn tool(mut self, tool: impl IntoElement) -> Self {
        self.tools.push(tool.into_any_element());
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
        let pad = side_pad(crate::zoom::unzoom(viewport.width));
        let terms_id = self.child_id("terms");
        let privacy_id = self.child_id("privacy");
        let scene_id = self.child_id("riverbank");
        let scroll_id = ElementId::NamedChild(self.id.clone().into(), self.view.clone());
        let topbar = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .min_h(px(TOPBAR))
            .px(px(pad))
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
                        .child(Text::new("switch-lead".into(), lead))
                        .child(action),
                )
            });
        let stage = div()
            .flex()
            .flex_col()
            .flex_1()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .gap(px(GAP))
            .pt(px(ABOVE))
            .px(px(pad))
            .pb(px(BELOW))
            .children(self.strip)
            .children(self.children);
        let foot = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .min_h(px(FOOT))
            .px(px(pad))
            .font_family(FONT_SANS.name)
            .text_size(px(FOOT_FONT * FONT_SANS.size_adjust))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(FOOT_GAP))
                    .child(
                        Link::new(terms_id, thelemail_i18n::m::auth_foot_terms())
                            .quiet()
                            .theme(theme)
                            .on_click(external(TERMS_URL)),
                    )
                    .child(
                        Link::new(privacy_id, thelemail_i18n::m::auth_foot_privacy())
                            .quiet()
                            .theme(theme)
                            .on_click(external(PRIVACY_URL)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(TOOLS_GAP))
                    .children(self.tools),
            );
        div()
            .id(self.id.clone())
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme.color(ColorToken::Bg))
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
                            .min_h_full()
                            .child(topbar)
                            .child(stage)
                            .child(Riverbank::new(scene_id).theme(theme))
                            .child(foot),
                    ),
            )
            .children(self.overlays)
    }
}

#[cfg(test)]
mod tests {
    use super::side_pad;

    #[test]
    fn the_side_padding_follows_the_window() {
        assert_eq!(side_pad(500.0), 24.0);
        assert!((side_pad(960.0) - 38.4).abs() < 1e-3);
        assert_eq!(side_pad(2000.0), 56.0);
    }
}
