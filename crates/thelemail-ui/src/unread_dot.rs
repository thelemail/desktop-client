use std::time::Duration;

use gpui_kit::{App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, div};

use crate::motion::{Bezier, Curve, EASE, Spec, animate};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;
use crate::zoom::px;

const DOT: f32 = 6.0;
const GAP: f32 = 7.0;

const SHRINK: Spec = Spec::new(
    Duration::from_millis(245),
    Curve::Bezier(Bezier::new(0.42, 0.0, 0.5, 1.0)),
);
const GROW: Spec = Spec::new(Duration::from_millis(175), EASE);
const APPEAR: Spec = Spec::new(Duration::from_millis(140), EASE);
const HOLD_MS: f32 = 60.0;
const FADE_MS: f32 = 175.0;
const FADE: Bezier = Bezier::new(0.4, 0.0, 0.5, 1.0);
const VANISH: Spec = Spec::new(
    Duration::from_millis((HOLD_MS + FADE_MS) as u64),
    Curve::Linear,
);

fn vanishing(left: f32) -> f32 {
    let elapsed = (1.0 - left) * (HOLD_MS + FADE_MS);
    let t = ((elapsed - HOLD_MS) / FADE_MS).clamp(0.0, 1.0);
    1.0 - FADE.value(f64::from(t)) as f32
}

#[derive(IntoElement)]
pub struct UnreadDot {
    id: ElementId,
    unread: bool,
    theme: Option<Theme>,
}

impl UnreadDot {
    pub fn new(id: impl Into<ElementId>, unread: bool) -> Self {
        Self {
            id: id.into(),
            unread,
            theme: None,
        }
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for UnreadDot {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let target = if self.unread { 1.0 } else { 0.0 };
        let (scale_spec, fade_spec) = if self.unread {
            (GROW, APPEAR)
        } else {
            (SHRINK, VANISH)
        };
        let part = |name: &'static str| ElementId::from((self.id.clone(), name));
        let scale = animate(part("scale"), target, scale_spec, window, cx).value;
        let fade = animate(part("fade"), target, fade_spec, window, cx).value;
        let opacity = if self.unread { fade } else { vanishing(fade) };
        div()
            .flex_none()
            .size(px(DOT))
            .mr(px(GAP))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .size(px(DOT * scale))
                    .rounded_full()
                    .opacity(opacity)
                    .bg(theme.color(ColorToken::Primary)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dot_holds_before_it_fades() {
        assert_eq!(vanishing(1.0), 1.0);
        assert_eq!(vanishing(1.0 - 59.0 / 235.0), 1.0);
        let middle = vanishing(0.4);
        assert!(middle > 0.0 && middle < 1.0);
        assert!(vanishing(0.0) < 1e-3);
    }
}
