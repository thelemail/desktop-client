use crate::zoom::px;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, relative,
};

use crate::brand::Mark;
use crate::load_state::indicator;
use crate::spinner::{STATUS_PERIOD, Spinner};
use crate::state::INDICATOR_MIN;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const MARK_SIZE: f32 = 40.0;
const MARK_GAP: f32 = 20.0;
const SPINNER: f32 = 18.0;
const SPINNER_GAP: f32 = 10.0;
const STATUS_FONT: f32 = 13.5;
const STATUS_LINE: f32 = 1.45;
const NOTE_GAP: f32 = 6.0;
const NOTE_FONT: f32 = 12.5;
const NOTE_LINE: f32 = 1.45;
const NOTE_LINES: f32 = 2.0;
const NOTE_MEASURE: f32 = 320.0;

#[derive(IntoElement)]
pub struct Splash {
    id: ElementId,
    status: SharedString,
    note: Option<SharedString>,
    theme: Option<Theme>,
}

impl Splash {
    pub fn new(id: impl Into<ElementId>, status: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            status: status.into(),
            note: None,
            theme: None,
        }
    }

    pub fn note(mut self, note: Option<impl Into<SharedString>>) -> Self {
        self.note = note.map(Into::into);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for Splash {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let id = self.id;
        let shown = indicator(
            ElementId::NamedChild(id.clone().into(), "shown".into()),
            true,
            (),
            INDICATOR_MIN,
            window,
            cx,
        );
        let spinner = if shown {
            Spinner::new(
                ElementId::NamedChild(id.clone().into(), "spinner".into()),
                SPINNER,
                theme.color(ColorToken::Pine600),
            )
            .ring(theme.color(ColorToken::Pine100))
            .period(STATUS_PERIOD)
            .into_any_element()
        } else {
            div().flex_none().size(px(SPINNER)).into_any_element()
        };
        let label = match &self.note {
            Some(note) => SharedString::from(format!("{} {note}", self.status)),
            None => self.status.clone(),
        };
        div()
            .id(id.clone())
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(MARK_GAP))
            .font_family(FONT_SANS.name)
            .text_center()
            .child(
                Mark::new(ElementId::NamedChild(id.clone().into(), "mark".into()))
                    .size(MARK_SIZE)
                    .theme(theme),
            )
            .child(
                div()
                    .id(ElementId::NamedChild(id.into(), "status".into()))
                    .role(Role::Status)
                    .aria_label(label)
                    .flex()
                    .flex_col()
                    .items_center()
                    .opacity(if shown { 1.0 } else { 0.0 })
                    .child(spinner)
                    .child(
                        div()
                            .mt(px(SPINNER_GAP))
                            .text_size(px(STATUS_FONT * FONT_SANS.size_adjust))
                            .line_height(relative(STATUS_LINE))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(self.status),
                    )
                    .child(
                        div()
                            .mt(px(NOTE_GAP))
                            .w(px(NOTE_MEASURE))
                            .h(px(NOTE_FONT
                                * FONT_SANS.size_adjust
                                * NOTE_LINE
                                * NOTE_LINES))
                            .text_size(px(NOTE_FONT * FONT_SANS.size_adjust))
                            .line_height(relative(NOTE_LINE))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .children(self.note),
                    ),
            )
    }
}
