use crate::zoom::px;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Transformation, Window, accesskit, div, size,
};

use crate::a11y::A11yStateExt as _;
use crate::icons::{IconName, glyph};
use crate::motion::{BASE, EASE_OUT, Spec, ease_color, once};
use crate::spinner::Spinner;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const LIST_GAP: f32 = 16.0;
const ROW_GAP: f32 = 10.0;
const FONT: f32 = 14.5;
const SLOT: f32 = 21.0;
const MARK: f32 = 19.0;
const RING: f32 = 9.0;
const TICK_FROM: f32 = 0.4;
const TICK_POP: Duration = Duration::from_millis(320);
const INK: Spec = Spec::new(BASE, EASE_OUT);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Pending,
    Current,
    Done,
    Failed,
}

pub fn row_state(index: usize, at: usize, failed: bool) -> Row {
    match index.cmp(&at) {
        std::cmp::Ordering::Less => Row::Done,
        std::cmp::Ordering::Equal if failed => Row::Failed,
        std::cmp::Ordering::Equal => Row::Current,
        std::cmp::Ordering::Greater => Row::Pending,
    }
}

#[derive(IntoElement)]
pub struct WorkSteps {
    id: ElementId,
    lines: Vec<SharedString>,
    at: usize,
    failed: bool,
    theme: Option<Theme>,
}

impl WorkSteps {
    pub fn new(id: impl Into<ElementId>, lines: Vec<SharedString>, at: usize) -> Self {
        Self {
            id: id.into(),
            lines,
            at,
            failed: false,
            theme: None,
        }
    }

    pub fn failed(mut self, failed: bool) -> Self {
        self.failed = failed;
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

impl RenderOnce for WorkSteps {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let rows: Vec<_> = self
            .lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let state = row_state(i, self.at, self.failed);
                let ink = match state {
                    Row::Pending | Row::Failed => ColorToken::FgMuted,
                    Row::Current => ColorToken::Fg,
                    Row::Done => ColorToken::Link,
                };
                let ink = ease_color(
                    self.child_id(format!("ink-{i}")),
                    theme.color(ink),
                    INK,
                    window,
                    cx,
                );
                let slot = div()
                    .flex_none()
                    .size(px(SLOT))
                    .flex()
                    .items_center()
                    .justify_center();
                let slot = match state {
                    Row::Pending => slot.child(
                        div()
                            .size(px(RING))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.color(ColorToken::BorderControl)),
                    ),
                    Row::Failed => slot.child(glyph(
                        IconName::Error,
                        px(MARK),
                        theme.color(ColorToken::Danger700),
                    )),
                    Row::Current => slot.child(Spinner::new(
                        self.child_id(format!("spin-{i}")),
                        MARK,
                        theme.color(ColorToken::Primary),
                    )),
                    Row::Done => {
                        let shown = once(
                            self.child_id(format!("tick-{i}")),
                            Duration::ZERO,
                            TICK_POP,
                            EASE_OUT,
                            window,
                            cx,
                        );
                        let scale = TICK_FROM + (1.0 - TICK_FROM) * shown;
                        slot.child(
                            div().opacity(shown).child(
                                glyph(IconName::Check, px(MARK), theme.color(ColorToken::Primary))
                                    .with_transformation(Transformation::scale(size(scale, scale))),
                            ),
                        )
                    }
                };
                div()
                    .id(self.child_id(format!("row-{i}")))
                    .role(Role::ListItem)
                    .aria_label(line.clone())
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(self.lines.len())
                    .flex()
                    .items_center()
                    .gap(px(ROW_GAP))
                    .text_color(ink)
                    .child(slot)
                    .child(div().flex_1().min_w_0().child(line.clone()))
            })
            .collect();
        div()
            .id(self.id.clone())
            .w_full()
            .flex()
            .flex_col()
            .font_family(FONT_SANS.name)
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .child(
                div()
                    .id(self.child_id("list"))
                    .role(Role::List)
                    .when_some(self.lines.get(self.at).cloned(), |el, line| {
                        el.aria_value(line)
                    })
                    .flex()
                    .flex_col()
                    .gap(px(LIST_GAP))
                    .children(rows)
                    .a11y_state(!self.failed && self.at < self.lines.len(), false)
                    .live(accesskit::Live::Polite),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_before_the_cursor_are_done() {
        assert_eq!(row_state(0, 2, false), Row::Done);
        assert_eq!(row_state(2, 2, false), Row::Current);
        assert_eq!(row_state(3, 2, false), Row::Pending);
    }

    #[test]
    fn a_failure_marks_only_the_current_row() {
        assert_eq!(row_state(1, 2, true), Row::Done);
        assert_eq!(row_state(2, 2, true), Row::Failed);
        assert_eq!(row_state(3, 2, true), Row::Pending);
    }
}
