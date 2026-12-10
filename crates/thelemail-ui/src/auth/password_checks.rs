use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Text, Window, div,
};
use thelemail_i18n::messages as m;

use crate::icons::{Icon, IconName};
use crate::motion::{BASE, EASE_OUT, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const BARS: usize = 4;
const BAR_H: f32 = 4.0;
const METER_H: f32 = 18.0;
const LABEL_W: f32 = 84.0;
const LABEL_FONT: f32 = 12.0;
const CHECK_FONT: f32 = 13.0;
const CHECK_ICON: f32 = 12.0;
const DOT: f32 = 5.0;
const TONE: Spec = Spec::new(BASE, EASE_OUT);

fn bar_tone(score: usize) -> ColorToken {
    match score {
        1 => ColorToken::Danger500,
        2 => ColorToken::Warning500,
        _ => ColorToken::Success500,
    }
}

#[derive(IntoElement)]
pub struct PasswordChecks {
    id: ElementId,
    score: usize,
    label: SharedString,
    checks: Vec<(SharedString, bool)>,
    theme: Option<Theme>,
}

impl PasswordChecks {
    pub fn new(id: impl Into<ElementId>, score: usize, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            score: score.min(BARS),
            label: label.into(),
            checks: Vec::new(),
            theme: None,
        }
    }

    pub fn check(mut self, label: impl Into<SharedString>, met: bool) -> Self {
        self.checks.push((label.into(), met));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn child_id(&self, name: impl Into<SharedString>) -> ElementId {
        ElementId::NamedChild(self.id.clone().into(), name.into())
    }
}

impl RenderOnce for PasswordChecks {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let tone = bar_tone(self.score);
        let bars: Vec<_> = (1..=BARS)
            .map(|i| {
                let color = ease_color(
                    self.child_id(format!("bar-{i}")),
                    theme.color(if i <= self.score {
                        tone
                    } else {
                        ColorToken::Border
                    }),
                    TONE,
                    window,
                    cx,
                );
                div()
                    .flex_1()
                    .h(px(BAR_H))
                    .rounded(px(BAR_H / 2.0))
                    .bg(color)
            })
            .collect();
        let checks_id = self.child_id("checks");
        let checks: Vec<_> = self
            .checks
            .iter()
            .enumerate()
            .map(|(i, (label, met))| {
                let color = ease_color(
                    self.child_id(format!("check-{i}")),
                    theme.color(if *met {
                        ColorToken::Fg
                    } else {
                        ColorToken::FgMuted
                    }),
                    TONE,
                    window,
                    cx,
                );
                div()
                    .id(self.child_id(format!("check-row-{i}")))
                    .role(Role::ListItem)
                    .aria_label(if *met {
                        m::desktop_a11y_check_met(label)
                    } else {
                        m::desktop_a11y_check_unmet(label)
                    })
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_color(color)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(px(14.0))
                            .map(|el| {
                                if *met {
                                    el.child(
                                        Icon::hidden(IconName::Check)
                                            .size(CHECK_ICON)
                                            .color(theme.color(ColorToken::Success500)),
                                    )
                                } else {
                                    el.child(
                                        div()
                                            .size(px(DOT))
                                            .rounded_full()
                                            .bg(theme.color(ColorToken::FgFaint)),
                                    )
                                }
                            }),
                    )
                    .child(label.clone())
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .font_family(FONT_SANS.name)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .h(px(METER_H))
                    .children(bars)
                    .child(
                        div()
                            .flex_none()
                            .w(px(LABEL_W))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_right()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(LABEL_FONT * FONT_SANS.size_adjust))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new("strength".into(), self.label)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .text_size(px(CHECK_FONT * FONT_SANS.size_adjust))
                    .id(checks_id)
                    .role(Role::List)
                    .children(checks),
            )
    }
}
