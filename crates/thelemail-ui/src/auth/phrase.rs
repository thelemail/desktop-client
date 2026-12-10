use crate::zoom::px;
use std::time::Duration;

use gpui_kit::base::input::InputState;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, ElementId, Entity, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use thelemail_i18n::messages as m;

use crate::motion::{EASE, EASE_OUT, FAST, Spec, ease_color, once};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO};

pub const PHRASE_COLUMNS: u16 = 3;
const CELL_H: f32 = 42.0;
const CELL_RADIUS: f32 = 8.8;
const CELL_PAD: f32 = 10.0;
const GRID_GAP: f32 = 6.0;
const NUMBER_W: f32 = 16.0;
const NUMBER_FONT: f32 = 11.0;
const WORD_FONT: f32 = 14.0;
const HIDDEN: &str = "••••••";
const REVEAL_STAGGER: Duration = Duration::from_millis(30);
const REVEAL_RUN: Duration = Duration::from_millis(520);
const TONE: Spec = Spec::new(FAST, EASE);

pub fn phrase_grid() -> Div {
    div()
        .grid()
        .grid_cols(PHRASE_COLUMNS)
        .gap(px(GRID_GAP))
        .w_full()
}

fn number(n: usize, theme: &Theme) -> Div {
    div()
        .flex_none()
        .w(px(NUMBER_W))
        .text_right()
        .text_size(px(NUMBER_FONT * FONT_MONO.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
        .child(SharedString::from(n.to_string()))
}

fn cell(theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .h(px(CELL_H))
        .px(px(CELL_PAD))
        .rounded(px(CELL_RADIUS))
        .font_family(FONT_MONO.name)
        .text_size(px(WORD_FONT * FONT_MONO.size_adjust))
        .bg(theme.color(ColorToken::Surface))
}

#[derive(IntoElement)]
pub struct WordCell {
    id: ElementId,
    number: usize,
    input: Entity<InputState>,
    label: SharedString,
    invalid: bool,
    disabled: bool,
    theme: Option<Theme>,
}

impl WordCell {
    pub fn new(
        id: impl Into<ElementId>,
        number: usize,
        input: &Entity<InputState>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            number,
            input: input.clone(),
            label: label.into(),
            invalid: false,
            disabled: false,
            theme: None,
        }
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for WordCell {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let focused = self.input.focus_handle(cx).is_focused(window) && !self.disabled;
        let (bg, edge) = if self.invalid {
            (ColorToken::Danger100, ColorToken::Danger500)
        } else if focused {
            (ColorToken::Surface, ColorToken::Primary)
        } else {
            (ColorToken::Surface, ColorToken::BorderControl)
        };
        let edge = ease_color(
            ElementId::NamedChild(self.id.clone().into(), "edge".into()),
            theme.color(edge),
            TONE,
            window,
            cx,
        );
        let input = self.input.clone();
        cell(&theme)
            .id(self.id.clone())
            .border(px(if focused { 1.5 } else { 1.0 }))
            .border_color(edge)
            .bg(theme.color(bg))
            .when(self.disabled, |el| el.opacity(0.6))
            .when(!self.disabled, |el| {
                el.cursor_text().on_click(move |_, window, cx| {
                    input.update(cx, |state, cx| state.focus(window, cx));
                })
            })
            .child(number(self.number, &theme))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&self.input)
                        .id(ElementId::NamedChild(
                            self.id.clone().into(),
                            "input".into(),
                        ))
                        .appearance(false)
                        .disabled(self.disabled)
                        .aria_label(self.label)
                        .w_full()
                        .font_family(FONT_MONO.name)
                        .text_size(px(WORD_FONT * FONT_MONO.size_adjust))
                        .text_color(theme.color(ColorToken::FgStrong)),
                ),
            )
    }
}

#[derive(IntoElement)]
pub struct PhraseWord {
    id: ElementId,
    number: usize,
    word: SharedString,
    shown: bool,
    theme: Option<Theme>,
}

impl PhraseWord {
    pub fn new(id: impl Into<ElementId>, number: usize, word: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            number,
            word: word.into(),
            shown: false,
            theme: None,
        }
    }

    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for PhraseWord {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let shown = self.shown && !self.word.is_empty();
        let (text, color, opacity) = if shown {
            let delay = REVEAL_STAGGER * (self.number.saturating_sub(1)) as u32;
            let p = once(
                ElementId::NamedChild(self.id.clone().into(), "reveal".into()),
                delay,
                REVEAL_RUN,
                EASE_OUT,
                window,
                cx,
            );
            (self.word.clone(), ColorToken::FgStrong, 0.4 + 0.6 * p)
        } else {
            (SharedString::from(HIDDEN), ColorToken::FgFaint, 1.0)
        };
        cell(&theme)
            .id(self.id.clone())
            .role(Role::ListItem)
            .aria_label(if shown {
                m::desktop_a11y_word_shown(self.number, &self.word)
            } else {
                m::desktop_a11y_word_hidden(self.number)
            })
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .child(number(self.number, &theme))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.color(color))
                    .opacity(opacity)
                    .child(text),
            )
    }
}
