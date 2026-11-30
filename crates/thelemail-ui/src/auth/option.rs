use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use crate::choice::{child, focus, hovered, ring, set_hover};
use crate::icons::{Icon, IconName};
use crate::motion::{EASE_OUT, FAST, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const RADIUS: f32 = 12.0;
const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const TILE: f32 = 36.0;
const TILE_RADIUS: f32 = 9.0;
const ICON: f32 = 17.0;
const CHEVRON: f32 = 16.0;
const LABEL: f32 = 14.0;
const PICK: f32 = 13.0;
const COLOR: Spec = Spec::new(FAST, EASE_OUT);

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct AuthOption {
    id: ElementId,
    icon: IconName,
    label: SharedString,
    pick: SharedString,
    disabled: bool,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl AuthOption {
    pub fn new(
        id: impl Into<ElementId>,
        icon: IconName,
        label: impl Into<SharedString>,
        pick: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            pick: pick.into(),
            disabled: false,
            theme: None,
            on_click: None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for AuthOption {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let hover = hovered(&self.id, window, cx);
        let lit = *hover.read(cx) && !self.disabled;
        let bg = ease_color(
            child(&self.id, "bg"),
            theme.color(if lit {
                ColorToken::BgRaised
            } else {
                ColorToken::Surface
            }),
            COLOR,
            window,
            cx,
        );
        let border = ease_color(
            child(&self.id, "border"),
            theme.color(if lit {
                ColorToken::BorderStrong
            } else {
                ColorToken::Border
            }),
            COLOR,
            window,
            cx,
        );
        let handle = focus(&self.id, window, cx);
        let keyboard = handle.is_focused(window) && window.last_input_was_keyboard();
        let on_click = self.on_click.filter(|_| !self.disabled);
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(GAP))
            .w_full()
            .p(px(PAD))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(border)
            .bg(bg)
            .role(Role::Button)
            .aria_label(self.label.clone())
            .when(self.disabled, |el| el.opacity(0.5).cursor_not_allowed())
            .when(!self.disabled, |el| {
                el.cursor_pointer()
                    .track_focus(&handle.clone().tab_index(0).tab_stop(true))
            })
            .on_hover(set_hover(hover))
            .when_some(on_click, |el, on_click| {
                el.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(TILE))
                    .rounded(px(TILE_RADIUS))
                    .bg(theme.color(ColorToken::BgSunken))
                    .child(
                        Icon::hidden(self.icon)
                            .size(ICON)
                            .color(theme.color(ColorToken::FgMuted)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .font_family(FONT_SANS.name)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(LABEL * FONT_SANS.size_adjust))
                            .line_height(relative(1.3))
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(self.label),
                    )
                    .child(
                        div()
                            .text_size(px(PICK * FONT_SANS.size_adjust))
                            .line_height(relative(1.4))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(self.pick),
                    ),
            )
            .child(
                Icon::hidden(IconName::ChevronRight)
                    .size(CHEVRON)
                    .color(theme.color(ColorToken::FgFaint)),
            )
            .when(keyboard, |el| {
                el.child(ring(1.0, RADIUS, theme.color(ColorToken::FocusRing)))
            })
    }
}
