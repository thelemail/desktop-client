use std::time::Duration;

use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Text, Window, div,
};

use super::gate::Gate;
use super::scene::set_gate;
use super::step_pills::StepPills;
use crate::motion::{Bezier, Curve, once};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_DISPLAY, FONT_SANS};

const TITLE: f32 = 34.0;
const TITLE_PROMINENT: f32 = 40.0;
const TITLE_LINE: f32 = 1.09;
const TITLE_WEIGHT: f32 = 560.0;
const LEDE: f32 = 14.0;
const LEDE_ABOVE: f32 = 12.0;
const LEAD_BELOW: f32 = 26.0;
const LEAD_BELOW_COMPACT: f32 = 20.0;
const PILLS_BELOW: f32 = 16.0;
pub(crate) const FORM_GAP: f32 = 18.0;
const FORM_GAP_COMPACT: f32 = 14.0;
const RISE: f32 = 4.0;
const EASE: Curve = Curve::Bezier(Bezier::new(0.27, 0.0, 0.2, 1.0));
const LEAD_DELAY: Duration = Duration::from_millis(35);
const LEAD_RUN: Duration = Duration::from_millis(200);
const FORM_DELAY: Duration = Duration::from_millis(100);
const FORM_RUN: Duration = Duration::from_millis(205);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StepWidth {
    Narrow,
    #[default]
    Wide,
    Plan,
}

impl StepWidth {
    pub const fn px(self) -> f32 {
        match self {
            Self::Narrow => 374.0,
            Self::Wide => 420.0,
            Self::Plan => 514.0,
        }
    }
}

#[derive(IntoElement)]
pub struct AuthStep {
    id: ElementId,
    title: SharedString,
    lede: Option<AnyElement>,
    pills: Option<StepPills>,
    children: Vec<AnyElement>,
    width: StepWidth,
    gate: Gate,
    prominent: bool,
    compact: bool,
    theme: Option<Theme>,
}

impl AuthStep {
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            lede: None,
            pills: None,
            children: Vec::new(),
            width: StepWidth::default(),
            gate: Gate::Open,
            prominent: false,
            compact: false,
            theme: None,
        }
    }

    pub fn lede(mut self, lede: impl Into<SharedString>) -> Self {
        self.lede = Some(Text::new("lede".into(), lede.into()).into_any_element());
        self
    }

    pub fn lede_content(mut self, lede: impl IntoElement) -> Self {
        self.lede = Some(lede.into_any_element());
        self
    }

    pub fn pills(mut self, pills: StepPills) -> Self {
        self.pills = Some(pills);
        self
    }

    pub fn width(mut self, width: StepWidth) -> Self {
        self.width = width;
        self
    }

    pub fn gate(mut self, gate: Gate) -> Self {
        self.gate = gate;
        self
    }

    pub fn prominent(mut self) -> Self {
        self.prominent = true;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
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

impl ParentElement for AuthStep {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

fn rising(shown: f32) -> gpui_kit::Div {
    div()
        .relative()
        .top(px(RISE * (1.0 - shown)))
        .opacity(shown)
}

impl RenderOnce for AuthStep {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        set_gate(self.gate, cx);
        let lead_id = self.child_id("lead");
        let form_id = self.child_id("form");
        let lead = once(lead_id, LEAD_DELAY, LEAD_RUN, EASE, window, cx);
        let form = once(form_id, FORM_DELAY, FORM_RUN, EASE, window, cx);
        let size = if self.prominent {
            TITLE_PROMINENT
        } else {
            TITLE
        };
        let (below, gap) = if self.compact {
            (LEAD_BELOW_COMPACT, FORM_GAP_COMPACT)
        } else {
            (LEAD_BELOW, FORM_GAP)
        };
        let has_form = !self.children.is_empty();
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .w(px(self.width.px()))
            .max_w_full()
            .font_family(FONT_SANS.name)
            .text_size(px(LEDE * FONT_SANS.size_adjust))
            .when_some(self.pills, |el, pills| {
                el.child(div().pb(px(PILLS_BELOW)).child(pills))
            })
            .child(
                rising(lead)
                    .flex()
                    .flex_col()
                    .when(has_form, |el| el.pb(px(below)))
                    .child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(self.title.clone())
                            .font_family(FONT_DISPLAY.name)
                            .font_weight(FontWeight(TITLE_WEIGHT))
                            .text_size(px(size))
                            .line_height(px(size * TITLE_LINE))
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(self.title),
                    )
                    .when_some(self.lede, |el, lede| {
                        el.child(
                            div()
                                .mt(px(LEDE_ABOVE))
                                .line_height(px(LEDE * 1.5))
                                .text_color(theme.color(ColorToken::FgMuted))
                                .child(lede),
                        )
                    }),
            )
            .when(has_form, |el| {
                el.child(
                    rising(form)
                        .flex()
                        .flex_col()
                        .gap(px(gap))
                        .children(self.children),
                )
            })
    }
}
