use crate::zoom::px;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, relative,
};

use crate::motion::{BASE, EASE, Spec, animate};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;

const BAR: f32 = 3.0;
const GROW: Spec = Spec::new(BASE, EASE);

#[derive(IntoElement)]
pub struct ProgressBar {
    id: ElementId,
    fraction: f32,
    label: SharedString,
    theme: Option<Theme>,
}

impl ProgressBar {
    pub fn new(id: impl Into<ElementId>, fraction: f32) -> Self {
        Self {
            id: id.into(),
            fraction: fraction.clamp(0.0, 1.0),
            label: SharedString::default(),
            theme: None,
        }
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for ProgressBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let fill = animate(
            ElementId::NamedChild(self.id.clone().into(), "fill".into()),
            self.fraction,
            GROW,
            window,
            cx,
        )
        .value;
        div()
            .id(self.id)
            .role(Role::ProgressIndicator)
            .aria_label(self.label)
            .aria_numeric_value(f64::from(self.fraction * 100.0).round())
            .h(px(BAR))
            .w_full()
            .rounded_full()
            .overflow_hidden()
            .bg(theme.color(ColorToken::BorderStrong))
            .child(
                div()
                    .h_full()
                    .w(relative(fill.clamp(0.0, 1.0)))
                    .rounded_full()
                    .bg(theme.color(ColorToken::Primary)),
            )
    }
}
