use crate::face::{Face, FaceExt as _};
use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, relative,
};

use crate::badge::{Badge, BadgeTone};
use crate::icons::Art;
use crate::motion::{EASE, FAST, Spec, ease_color};
use crate::text::bundled_weight;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, NAV_ROW_H};

pub const HEIGHT_TOUCH: f32 = 40.0;
const PAD_X: f32 = 9.0;
const GAP: f32 = 11.0;
const ICON: f32 = 16.0;
const FONT: f32 = 13.5;
const WEIGHT: f32 = 450.0;
const WEIGHT_ACTIVE: f32 = 620.0;
const FADE: Spec = Spec::new(FAST, EASE);

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowLook {
    pub bg: Option<ColorToken>,
    pub ink: ColorToken,
    pub count: BadgeTone,
    pub weight: f32,
}

pub fn row_look(active: bool, hovered: bool, inbox: bool) -> RowLook {
    RowLook {
        bg: if active {
            Some(ColorToken::Pine100)
        } else if hovered {
            Some(ColorToken::BgSunken)
        } else {
            None
        },
        ink: if active {
            ColorToken::Pine700
        } else if hovered {
            ColorToken::FgStrong
        } else {
            ColorToken::FgMuted
        },
        count: if active {
            BadgeTone::Raised
        } else if inbox {
            BadgeTone::Brand
        } else {
            BadgeTone::Neutral
        },
        weight: if active { WEIGHT_ACTIVE } else { WEIGHT },
    }
}

pub(crate) fn row_count(id: ElementId, count: u64, tone: BadgeTone, theme: Theme) -> Badge {
    Badge::count(id, usize::try_from(count).unwrap_or(usize::MAX))
        .tone(tone)
        .theme(theme)
}

#[derive(IntoElement)]
pub struct NavRow {
    id: ElementId,
    icon: Art,
    label: SharedString,
    count: Option<u64>,
    accessibility_label: Option<SharedString>,
    active: bool,
    expanded: Option<bool>,
    inbox: bool,
    touch: bool,
    trailing: Option<AnyElement>,
    on_click: Option<Click>,
    theme: Option<Theme>,
}

impl NavRow {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<Art>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            count: None,
            accessibility_label: None,
            active: false,
            expanded: None,
            inbox: false,
            touch: false,
            trailing: None,
            on_click: None,
            theme: None,
        }
    }

    pub fn count(mut self, count: Option<u64>) -> Self {
        self.count = count.filter(|c| *c > 0);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn inbox(mut self, inbox: bool) -> Self {
        self.inbox = inbox;
        self
    }

    pub fn touch(mut self, touch: bool) -> Self {
        self.touch = touch;
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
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

impl RenderOnce for NavRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let hover = window
            .use_keyed_state(self.child_id("hover"), cx, |_, _| false)
            .clone();
        let focus = window
            .use_keyed_state(self.child_id("focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let hovered = *hover.read(cx);
        let look = row_look(self.active, hovered, self.inbox);
        let bg = ease_color(
            self.child_id("bg"),
            look.bg
                .map_or_else(Hsla::transparent_black, |t| theme.color(t)),
            FADE,
            window,
            cx,
        );
        let label = ease_color(
            self.child_id("label"),
            theme.color(look.ink),
            FADE,
            window,
            cx,
        );
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let icon = self.icon.show(
            self.child_id("icon"),
            self.active || self.expanded == Some(true),
            ICON,
            label,
        );
        let count = self
            .count
            .map(|count| row_count(self.child_id("count"), count, look.count, theme));
        let on_click = self.on_click.clone();
        div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(PAD_X))
            .h(px(if self.touch { HEIGHT_TOUCH } else { NAV_ROW_H }))
            .face(if keyboard {
                Face::new(bg).edge_width(theme.color(ColorToken::Pine600), 2.0)
            } else {
                Face::new(bg)
            })
            .cursor_pointer()
            .when(keyboard, |el| el.px(px(PAD_X - 2.0)))
            .role(if self.expanded.is_some() {
                Role::Button
            } else {
                Role::Link
            })
            .when_some(self.expanded, |el, open| el.aria_expanded(open))
            .aria_label(
                self.accessibility_label
                    .clone()
                    .unwrap_or_else(|| self.label.clone()),
            )
            .aria_selected(self.active)
            .track_focus(&focus.tab_index(0).tab_stop(true))
            .on_hover(move |hovered, _, cx| {
                hover.update(cx, |state, cx| {
                    *state = *hovered;
                    cx.notify();
                });
            })
            .on_click(move |event, window, cx| {
                if let Some(on_click) = on_click.as_ref() {
                    on_click(event, window, cx);
                }
            })
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_family(FONT_SANS.name)
                    .text_size(px(FONT * FONT_SANS.size_adjust))
                    .line_height(relative(1.5))
                    .font_weight(bundled_weight(look.weight))
                    .text_color(label)
                    .child(self.label),
            )
            .children(count)
            .children(self.trailing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_active_row_is_pine_and_lifts_its_count() {
        for inbox in [false, true] {
            let look = row_look(true, false, inbox);
            assert_eq!(look.bg, Some(ColorToken::Pine100));
            assert_eq!(look.ink, ColorToken::Pine700);
            assert_eq!(look.count, BadgeTone::Raised);
            assert_eq!(look.weight, WEIGHT_ACTIVE);
        }
    }

    #[test]
    fn only_the_inbox_count_is_green_at_rest() {
        assert_eq!(row_look(false, false, true).count, BadgeTone::Brand);
        assert_eq!(row_look(false, false, false).count, BadgeTone::Neutral);
    }

    #[test]
    fn hover_sinks_the_row_and_strengthens_the_text() {
        let look = row_look(false, true, false);
        assert_eq!(look.bg, Some(ColorToken::BgSunken));
        assert_eq!(look.ink, ColorToken::FgStrong);
        let rest = row_look(false, false, false);
        assert_eq!(rest.bg, None);
        assert_eq!(rest.ink, ColorToken::FgMuted);
    }
}
