use crate::zoom::px;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    StatefulInteractiveElement, Styled, Window, div,
};
use thelemail_i18n::m;

use crate::motion::{BASE, EASE_OUT, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;

const WIDTH: f32 = 88.0;
const HEIGHT: f32 = 3.0;
const GAP: f32 = 5.0;
const FILL: Spec = Spec::new(BASE, EASE_OUT);

#[derive(IntoElement)]
pub struct StepPills {
    id: ElementId,
    total: usize,
    current: usize,
    theme: Option<Theme>,
}

impl StepPills {
    pub fn new(id: impl Into<ElementId>, total: usize, current: usize) -> Self {
        Self {
            id: id.into(),
            total,
            current,
            theme: None,
        }
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for StepPills {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let pills: Vec<_> = (0..self.total)
            .map(|i| {
                let token = if i <= self.current {
                    ColorToken::Primary
                } else {
                    ColorToken::Border
                };
                let id = ElementId::NamedChild(self.id.clone().into(), format!("{i}").into());
                let fill = ease_color(id, theme.color(token), FILL, window, cx);
                div().flex_1().h(px(HEIGHT)).rounded_full().bg(fill)
            })
            .collect();
        let step = (self.current + 1).min(self.total);
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(m::auth_step_of(step as u64, self.total as u64))
            .aria_numeric_value(step as f64)
            .aria_min_numeric_value(1.0)
            .aria_max_numeric_value(self.total as f64)
            .flex()
            .gap(px(GAP))
            .w(px(WIDTH))
            .children(pills)
    }
}
