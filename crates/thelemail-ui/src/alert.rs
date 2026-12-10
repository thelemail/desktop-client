use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, Styled, Text, Window, div, relative,
};
use thelemail_i18n::Rich;

use crate::icons::{Icon, IconName};
use crate::layout::nav_is_drawer;
use crate::motion::{mix, ring};
use crate::rich::Spans;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const MIN_HEIGHT: f32 = 46.0;
const PAD_X: f32 = 18.0;
const PAD_Y: f32 = 7.0;
const GAP: f32 = 12.0;
const FONT: f32 = 13.5;
const BADGE: f32 = 27.0;
const GLYPH: f32 = 15.0;
const DOT: f32 = 8.0;
const DETAIL_MIN: f32 = 220.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertTone {
    Danger,
    Warning,
    Info,
}

impl AlertTone {
    fn tokens(self) -> (ColorToken, ColorToken, ColorToken) {
        match self {
            Self::Danger => (
                ColorToken::Danger100,
                ColorToken::Danger500,
                ColorToken::Danger700,
            ),
            Self::Warning => (
                ColorToken::Warning100,
                ColorToken::Warning500,
                ColorToken::Warning700,
            ),
            Self::Info => (
                ColorToken::Info100,
                ColorToken::Info500,
                ColorToken::Info700,
            ),
        }
    }
}

enum Detail {
    Text(SharedString),
    Rich(Rich),
}

#[derive(IntoElement)]
pub struct Alert {
    id: ElementId,
    tone: AlertTone,
    icon: IconName,
    title: SharedString,
    detail: Option<Detail>,
    pulse: bool,
    actions: Vec<AnyElement>,
    theme: Option<Theme>,
}

impl Alert {
    pub fn new(
        id: impl Into<ElementId>,
        tone: AlertTone,
        icon: IconName,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            tone,
            icon,
            title: title.into(),
            detail: None,
            pulse: false,
            actions: Vec::new(),
            theme: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(Detail::Text(detail.into()));
        self
    }

    pub fn rich(mut self, detail: Rich) -> Self {
        self.detail = Some(Detail::Rich(detail));
        self
    }

    pub fn pulse(mut self) -> Self {
        self.pulse = true;
        self
    }

    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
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

impl RenderOnce for Alert {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let (bg, accent, strong) = self.tone.tokens();
        let accent = theme.color(accent);
        let strong = theme.color(strong);
        let border = mix(theme.color(ColorToken::Border), accent, 0.3);
        let narrow = nav_is_drawer(crate::zoom::unzoom(window.viewport_size().width));
        let ring = self
            .pulse
            .then(|| ring(self.child_id("ring"), window, cx))
            .flatten();
        let pulse = self.pulse.then(|| {
            let warn = theme.color(ColorToken::Warning500);
            div()
                .relative()
                .flex_none()
                .size(px(DOT))
                .rounded_full()
                .bg(warn)
                .when_some(ring, |el, t| {
                    let grown = DOT + 8.0;
                    let size = grown * (0.7 + 0.8 * t);
                    let offset = (DOT - size) / 2.0;
                    el.child(
                        div()
                            .absolute()
                            .left(px(offset))
                            .top(px(offset))
                            .size(px(size))
                            .rounded_full()
                            .border(px(1.5))
                            .border_color(warn.opacity(0.6 * (1.0 - t))),
                    )
                })
        });
        let detail = self.detail.filter(|_| !narrow).map(|detail| {
            let muted = div()
                .flex_1()
                .min_w(px(DETAIL_MIN))
                .text_color(theme.color(ColorToken::FgMuted));
            match detail {
                Detail::Text(text) => muted.child(Text::new("detail".into(), text)),
                Detail::Rich(rich) => muted.child(Spans::new(&rich).text("detail", &theme)),
            }
        });
        let actions = (!self.actions.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.0))
                .children(self.actions)
        });
        div()
            .id(self.id.clone())
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(GAP))
            .min_h(px(MIN_HEIGHT))
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .bg(theme.color(bg))
            .border_b_1()
            .border_color(border)
            .font_family(FONT_SANS.name)
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .line_height(relative(1.45))
            .text_color(theme.color(ColorToken::Fg))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(BADGE))
                    .rounded_full()
                    .bg(theme.color(ColorToken::Surface).opacity(0.72))
                    .child(Icon::hidden(self.icon).size(GLYPH).color(strong)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(7.0))
                    .children(pulse)
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(strong)
                            .child(Text::new("title".into(), self.title)),
                    )
                    .children(detail),
            )
            .children(actions)
    }
}
