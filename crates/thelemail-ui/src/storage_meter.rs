use crate::zoom::px;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, FontFeatures, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, relative,
};

use crate::motion::{BASE, EASE, Spec, animate};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, WEIGHT_MEDIUM};

const LABEL_FONT: f32 = 10.5;
const BAR: f32 = 3.0;
const ROW_GAP: f32 = 7.0;
const PAD_TOP: f32 = 14.0;
const PAD_X: f32 = 9.0;
const PAD_BOTTOM: f32 = 2.0;
const INSET_PAD_X: f32 = 18.0;
const INSET_PAD_Y: f32 = 14.0;
const MARGIN_TOP: f32 = 12.0;
const GROW: Spec = Spec::new(BASE, EASE);
const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

pub fn storage_label(bytes: u64) -> String {
    if bytes == 0 {
        return "0 MB".into();
    }
    if bytes < GIB {
        let mb = (bytes as f64 / MIB as f64).round().max(1.0);
        return format!("{mb} MB");
    }
    let tenths = (bytes as f64 / GIB as f64 * 10.0).round() / 10.0;
    if tenths.fract() == 0.0 {
        format!("{tenths:.0} GB")
    } else {
        format!("{tenths:.1} GB")
    }
}

pub fn storage_fraction(used: u64, limit: u64) -> f32 {
    if limit == 0 {
        return 0.0;
    }
    (used as f64 / limit as f64).min(1.0) as f32
}

#[derive(IntoElement)]
pub struct StorageMeter {
    id: ElementId,
    title: SharedString,
    used: u64,
    limit: u64,
    inset: bool,
    theme: Option<Theme>,
}

impl StorageMeter {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        used: u64,
        limit: u64,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            used,
            limit,
            inset: false,
            theme: None,
        }
    }

    pub fn inset(mut self) -> Self {
        self.inset = true;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

impl RenderOnce for StorageMeter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let fraction = storage_fraction(self.used, self.limit);
        let fill = animate(
            ElementId::NamedChild(self.id.clone().into(), "fill".into()),
            fraction,
            GROW,
            window,
            cx,
        )
        .value;
        let used = storage_label(self.used);
        let limit = storage_label(self.limit);
        let text = |el: gpui_kit::Div| {
            el.font_family(FONT_MONO.name)
                .font_features(tabular())
                .text_size(px(LABEL_FONT * FONT_MONO.size_adjust))
                .line_height(relative(1.3))
                .text_color(theme.color(ColorToken::FgMuted))
        };
        div()
            .id(self.id.clone())
            .role(Role::Meter)
            .aria_label(self.title.clone())
            .aria_numeric_value(f64::from(fraction * 100.0).round())
            .aria_value(SharedString::from(format!("{used} / {limit}")))
            .map(|el| {
                if self.inset {
                    el.px(px(INSET_PAD_X)).py(px(INSET_PAD_Y))
                } else {
                    el.mt(px(MARGIN_TOP))
                        .pt(px(PAD_TOP))
                        .px(px(PAD_X))
                        .pb(px(PAD_BOTTOM))
                        .border_t_1()
                        .border_color(theme.color(ColorToken::BorderSoft))
                }
            })
            .child(
                text(div())
                    .flex()
                    .justify_between()
                    .mb(px(ROW_GAP))
                    .child(self.title)
                    .child(
                        div()
                            .flex()
                            .child(
                                div()
                                    .font_weight(FontWeight(WEIGHT_MEDIUM))
                                    .text_color(theme.color(ColorToken::FgMuted))
                                    .child(used),
                            )
                            .child(format!("\u{a0}/ {limit}")),
                    ),
            )
            .child(
                div()
                    .h(px(BAR))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.color(ColorToken::BorderStrong))
                    .child(
                        div()
                            .h_full()
                            .w(relative(fill.clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(theme.color(ColorToken::Primary)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_the_web_sidebar() {
        assert_eq!(storage_label(0), "0 MB");
        assert_eq!(storage_label(1), "1 MB");
        assert_eq!(storage_label(700 * 1024), "1 MB");
        assert_eq!(storage_label(250 * MIB + MIB / 2), "251 MB");
        assert_eq!(storage_label(GIB - 1), "1024 MB");
        assert_eq!(storage_label(GIB), "1 GB");
        assert_eq!(storage_label(GIB + GIB / 4), "1.3 GB");
        assert_eq!(storage_label(15 * GIB), "15 GB");
        assert_eq!(storage_label(15 * GIB + GIB / 50), "15 GB");
    }

    #[test]
    fn the_bar_fills_by_share_and_stops_at_full() {
        assert_eq!(storage_fraction(0, 0), 0.0);
        assert_eq!(storage_fraction(5, 10), 0.5);
        assert_eq!(storage_fraction(20, 10), 1.0);
    }
}
