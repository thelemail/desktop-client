use crate::zoom::px;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontFeatures, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Window, div, relative,
};

use crate::icons::{Gesture, IconName, StateIcon, Tint};
use crate::motion::{EASE, FAST, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_XS};

pub const HEIGHT_TOUCH: f32 = 40.0;
const PAD_X: f32 = 9.0;
const PAD_Y: f32 = 7.0;
const GAP: f32 = 11.0;
const ICON: f32 = 16.0;
const FONT: f32 = 13.5;
const COUNT_FONT: f32 = 11.0;
const WEIGHT: f32 = 450.0;
const WEIGHT_ACTIVE: f32 = 560.0;
const WEIGHT_UNREAD: f32 = 600.0;
const FADE: Spec = Spec::new(FAST, EASE);

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowLook {
    pub bg: Option<ColorToken>,
    pub label: ColorToken,
    pub icon: ColorToken,
    pub count: ColorToken,
    pub label_weight_active: bool,
    pub count_strong: bool,
}

pub fn row_look(active: bool, hovered: bool, unread: bool) -> RowLook {
    let bg = if active {
        Some(ColorToken::Pine100)
    } else if hovered {
        Some(ColorToken::BgSunken)
    } else {
        None
    };
    let count = if unread {
        ColorToken::Brass600
    } else if active {
        ColorToken::Pine600
    } else {
        ColorToken::FgMuted
    };
    RowLook {
        bg,
        label: if active || hovered {
            ColorToken::FgStrong
        } else {
            ColorToken::FgMuted
        },
        icon: if active {
            ColorToken::Pine600
        } else if hovered {
            ColorToken::FgMuted
        } else {
            ColorToken::FgFaint
        },
        count,
        label_weight_active: active,
        count_strong: unread,
    }
}

#[derive(IntoElement)]
pub struct NavRow {
    id: ElementId,
    icon: IconName,
    active_icon: Option<IconName>,
    gesture: Option<Gesture>,
    label: SharedString,
    count: Option<u64>,
    accessibility_label: Option<SharedString>,
    active: bool,
    unread: bool,
    touch: bool,
    trailing: Option<AnyElement>,
    on_click: Option<Click>,
    theme: Option<Theme>,
}

impl NavRow {
    pub fn new(id: impl Into<ElementId>, icon: IconName, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            active_icon: None,
            gesture: None,
            label: label.into(),
            count: None,
            accessibility_label: None,
            active: false,
            unread: false,
            touch: false,
            trailing: None,
            on_click: None,
            theme: None,
        }
    }

    pub fn active_icon(mut self, icon: IconName) -> Self {
        self.active_icon = Some(icon);
        self
    }

    pub fn gesture(mut self, gesture: Gesture) -> Self {
        self.gesture = Some(gesture);
        self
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

    pub fn unread(mut self, unread: bool) -> Self {
        self.unread = unread;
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

fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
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
        let unread = self.unread && self.count.is_some();
        let look = row_look(self.active, hovered, unread);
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
            theme.color(look.label),
            FADE,
            window,
            cx,
        );
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let mut icon = StateIcon::new(self.child_id("icon"), self.icon)
            .active(self.active)
            .size(ICON)
            .color(Tint::Token(look.icon));
        if let Some(active_icon) = self.active_icon {
            icon = icon.active_icon(active_icon);
        }
        if let Some(gesture) = self.gesture {
            icon = icon.gesture(gesture);
        }
        let count = self.count.map(|count| {
            div()
                .flex_none()
                .font_family(FONT_MONO.name)
                .font_features(tabular())
                .text_size(px(COUNT_FONT * FONT_MONO.size_adjust))
                .when(look.count_strong, |el| {
                    el.font_weight(FontWeight(WEIGHT_UNREAD))
                })
                .text_color(theme.color(look.count))
                .child(count.to_string())
        });
        let on_click = self.on_click.clone();
        div()
            .id(self.id.clone())
            .flex()
            .items_center()
            .gap(px(GAP))
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .when(self.touch, |el| el.min_h(px(HEIGHT_TOUCH)))
            .rounded(px(RADIUS_XS))
            .bg(bg)
            .cursor_pointer()
            .when(keyboard, |el| {
                el.border_2()
                    .border_color(theme.color(ColorToken::Pine600))
                    .px(px(PAD_X - 2.0))
                    .py(px(PAD_Y - 2.0))
            })
            .role(Role::Link)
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
                    .line_height(relative(1.4))
                    .font_weight(FontWeight(if look.label_weight_active {
                        WEIGHT_ACTIVE
                    } else {
                        WEIGHT
                    }))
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
    fn an_active_row_is_pine_and_its_count_follows() {
        let look = row_look(true, false, false);
        assert_eq!(look.bg, Some(ColorToken::Pine100));
        assert_eq!(look.icon, ColorToken::Pine600);
        assert_eq!(look.count, ColorToken::Pine600);
        assert_eq!(look.label, ColorToken::FgStrong);
        assert!(look.label_weight_active);
    }

    #[test]
    fn unread_counts_stay_brass_even_when_active() {
        let look = row_look(true, false, true);
        assert_eq!(look.count, ColorToken::Brass600);
        assert!(look.count_strong);
    }

    #[test]
    fn hover_sinks_the_row_and_strengthens_the_text() {
        let look = row_look(false, true, false);
        assert_eq!(look.bg, Some(ColorToken::BgSunken));
        assert_eq!(look.label, ColorToken::FgStrong);
        assert_eq!(look.icon, ColorToken::FgMuted);
        let rest = row_look(false, false, false);
        assert_eq!(rest.bg, None);
        assert_eq!(rest.label, ColorToken::FgMuted);
        assert_eq!(rest.icon, ColorToken::FgFaint);
        assert_eq!(rest.count, ColorToken::FgMuted);
    }
}
