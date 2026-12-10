use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Text, Window, canvas, div, point,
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
const GLOW_STOP: f32 = 0.7;
const GLOW_LAYERS: usize = 32;
const GLOW_SEGMENTS: usize = 72;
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

pub fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<(f32, f32)> {
    (0..GLOW_SEGMENTS)
        .map(|i| {
            let t = i as f32 / GLOW_SEGMENTS as f32 * std::f32::consts::TAU;
            (cx + rx * t.cos(), cy + ry * t.sin())
        })
        .collect()
}

pub fn ring_alpha(peak: f32, ring: usize) -> f32 {
    let middle = (ring as f32 + 0.5) / GLOW_LAYERS as f32;
    peak * middle
}

fn trace(path: &mut PathBuilder, points: &[(f32, f32)]) {
    for (i, (x, y)) in points.iter().enumerate() {
        if i == 0 {
            path.move_to(point(gpui_kit::px(*x), gpui_kit::px(*y)));
        } else {
            path.line_to(point(gpui_kit::px(*x), gpui_kit::px(*y)));
        }
    }
    path.close();
}

fn glows(theme: Theme) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let zoom = crate::zoom::factor();
            for glow in &GLOWS {
                let peak = match theme.appearance {
                    Appearance::Light => glow.light,
                    Appearance::Dark => glow.dark,
                };
                let base: Hsla = theme.color(glow.color);
                let cx = left + width * glow.x;
                let cy = top + height * glow.y;
                for ring in 0..GLOW_LAYERS {
                    let outer = GLOW_STOP * (ring + 1) as f32 / GLOW_LAYERS as f32;
                    let inner = GLOW_STOP * ring as f32 / GLOW_LAYERS as f32;
                    let mut path = PathBuilder::fill();
                    trace(
                        &mut path,
                        &ellipse_points(
                            cx,
                            cy,
                            glow.width * outer * zoom,
                            glow.height * outer * zoom,
                        ),
                    );
                    if ring > 0 {
                        let mut hole = ellipse_points(
                            cx,
                            cy,
                            glow.width * inner * zoom,
                            glow.height * inner * zoom,
                        );
                        hole.reverse();
                        trace(&mut path, &hole);
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(
                            path,
                            base.opacity(ring_alpha(peak, GLOW_LAYERS - 1 - ring)),
                        );
                    }
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

#[derive(IntoElement)]
pub struct AuthShell {
    id: ElementId,
    view: SharedString,
    switch: Option<(SharedString, AnyElement)>,
    strip: Option<AnyElement>,
    language: Option<AnyElement>,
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
            language: None,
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
        let height = crate::zoom::unzoom(viewport.height);
        let terms_id = self.child_id("terms");
        let privacy_id = self.child_id("privacy");
        let scroll_id = ElementId::NamedChild(self.id.clone().into(), self.view.clone());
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
                        .child(Text::new("switch-lead".into(), lead))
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
            .children(self.strip)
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
                    .quiet()
                    .theme(theme)
                    .on_click(external(TERMS_URL)),
            )
            .child(
                Link::new(privacy_id, thelemail_i18n::m::auth_foot_privacy())
                    .quiet()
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
            .child(glows(theme))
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
    fn rings_fade_linearly_from_the_peak_to_nothing() {
        let peak = 0.16;
        let inner = super::ring_alpha(peak, super::GLOW_LAYERS - 1);
        let outer = super::ring_alpha(peak, 0);
        assert!(inner < peak && inner > peak * 0.95);
        assert!(outer > 0.0 && outer < peak * 0.05);
    }

    #[test]
    fn the_glow_is_an_ellipse_around_its_centre() {
        let points = super::ellipse_points(10.0, 20.0, 900.0, 520.0);
        assert_eq!(points.len(), super::GLOW_SEGMENTS);
        assert!((points[0].0 - 910.0).abs() < 1e-3 && (points[0].1 - 20.0).abs() < 1e-3);
        let quarter = points[super::GLOW_SEGMENTS / 4];
        assert!((quarter.0 - 10.0).abs() < 1e-2 && (quarter.1 - 540.0).abs() < 1e-2);
    }

    #[test]
    fn the_stage_top_follows_the_web_clamp() {
        assert_eq!(stage_top(100.0), 24.0);
        assert!((stage_top(600.0) - 72.0).abs() < f32::EPSILON);
        assert_eq!(stage_top(2000.0), 128.0);
    }
}
