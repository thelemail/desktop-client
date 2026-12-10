use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Toggled, Window, accesskit, div, hsla, point,
};

use super::look::DISABLED_OPACITY;
use super::roving::{self, Pick};
use super::{Handler, is_enter};
use crate::a11y::A11yStateExt as _;
use crate::mail_chip::collection_color;
use crate::overlay::{Tip, tooltip_attach};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::ColorToken;

const SIZE: f32 = 20.0;
const GAP: f32 = 7.0;
const BORDER: f32 = 2.0;
const RING: f32 = 2.0;
const RING_ON: f32 = 1.0;
const RING_FOCUS: f32 = 3.0;

#[derive(Debug, Clone)]
pub struct Swatch {
    key: Option<SharedString>,
    label: SharedString,
}

impl Swatch {
    pub fn new(key: Option<impl Into<SharedString>>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.map(Into::into),
            label: label.into(),
        }
    }
}

#[derive(IntoElement)]
pub struct ColorSwatches {
    id: ElementId,
    swatches: Vec<Swatch>,
    value: Option<SharedString>,
    label: Option<SharedString>,
    disabled: bool,
    theme: Option<Theme>,
    on_change: Option<Handler<Option<SharedString>>>,
}

impl ColorSwatches {
    pub fn new(id: impl Into<ElementId>, swatches: Vec<Swatch>) -> Self {
        Self {
            id: id.into(),
            swatches,
            value: None,
            label: None,
            disabled: false,
            theme: None,
            on_change: None,
        }
    }

    pub fn value(mut self, value: Option<impl Into<SharedString>>) -> Self {
        self.value = value.map(Into::into);
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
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

    pub fn on_change(
        mut self,
        handler: impl Fn(Option<SharedString>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ColorSwatches {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let count = self.swatches.len();
        let selected = self
            .swatches
            .iter()
            .position(|s| s.key == self.value)
            .or((count > 0).then_some(0));
        let enabled = vec![!self.disabled; count];
        let handles = roving::handles(&self.id, count, window, cx);
        let stop = roving::stop(selected, &enabled);
        let keys: Vec<Option<SharedString>> = self.swatches.iter().map(|s| s.key.clone()).collect();
        let on_change = self.on_change.clone();
        let pick: Pick = Rc::new(move |ix, window, cx| {
            if let (Some(on_change), Some(key)) = (&on_change, keys.get(ix)) {
                on_change(key.clone(), window, cx);
            }
        });
        let ring = theme.color(ColorToken::Pine600);
        let interactive = !self.disabled;

        let mut items = Vec::with_capacity(count);
        for (ix, swatch) in self.swatches.into_iter().enumerate() {
            let item_id = ElementId::NamedChild(
                self.id.clone().into(),
                swatch.key.clone().unwrap_or_else(|| "none".into()),
            );
            let checked = selected == Some(ix);
            let handle = handles[ix].clone();
            let tip_focus = handle.clone();
            let focus_on_click = handle.clone();
            let keyboard = handle.is_focused(window) && window.last_input_was_keyboard();
            let pick = pick.clone();
            let tip = Tip::new(
                ElementId::NamedChild(item_id.clone().into(), "tip".into()),
                swatch.label.clone(),
            )
            .theme(theme);
            let (fill, border) = match swatch.key.as_deref() {
                Some(key) => (theme.color(collection_color(Some(key))), None),
                None => (
                    theme.color(ColorToken::Surface),
                    Some(theme.color(ColorToken::BorderStrong)),
                ),
            };
            let outline = (checked || keyboard).then(|| {
                let reach = if keyboard { RING_FOCUS } else { RING_ON } + RING;
                div()
                    .absolute()
                    .top(px(-reach))
                    .left(px(-reach))
                    .right(px(-reach))
                    .bottom(px(-reach))
                    .rounded_full()
                    .border(px(RING))
                    .border_color(ring)
            });
            let dot = div()
                .id(item_id)
                .relative()
                .flex_none()
                .size(px(SIZE))
                .rounded_full()
                .bg(fill)
                .border(px(BORDER))
                .border_color(border.unwrap_or(hsla(0.0, 0.0, 0.0, 0.0)))
                .shadow(vec![BoxShadow {
                    color: hsla(0.0, 0.0, 0.0, 0.08),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(0.0),
                    spread_radius: px(1.0),
                    inset: true,
                }])
                .when(interactive, |el| el.cursor_pointer())
                .when(!interactive, |el| el.opacity(DISABLED_OPACITY))
                .role(Role::RadioButton)
                .aria_label(swatch.label.clone())
                .aria_toggled(if checked {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .aria_position_in_set(ix + 1)
                .aria_size_of_set(count)
                .when(interactive, |el| {
                    el.track_focus(&handle.tab_index(0).tab_stop(stop == Some(ix)))
                })
                .on_click(move |event, window, cx| {
                    if !interactive || is_enter(event) {
                        return;
                    }
                    window.focus(&focus_on_click, cx);
                    if !checked {
                        pick(ix, window, cx);
                    }
                })
                .children(outline);
            items.push(
                tooltip_attach(dot, Some(tip), Some(&tip_focus), |_, _, _| {}, window, cx)
                    .a11y_state(false, !interactive),
            );
        }

        div()
            .id(self.id.clone())
            .flex()
            .flex_wrap()
            .gap(px(GAP))
            .role(Role::RadioGroup)
            .aria_orientation(accesskit::Orientation::Horizontal)
            .when_some(self.label, |el, label| el.aria_label(label))
            .on_key_down(roving::on_key(handles, enabled, true, pick))
            .children(items)
            .a11y_state(false, self.disabled)
    }
}
