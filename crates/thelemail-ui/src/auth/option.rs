use crate::choice::RING_WIDTH;
use crate::face;
use crate::face::{Face, FaceExt as _};
use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, relative,
};

use crate::choice::{child, focus, hovered, set_hover};
use crate::icons::{Icon, IconName};
use crate::motion::{EASE_OUT, FAST, Spec, ease_color, mix};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const PAD: f32 = 14.0;
const GAP: f32 = 12.0;
const TILE: f32 = 36.0;
const ICON: f32 = 17.0;
const CHEVRON: f32 = 16.0;
const LABEL: f32 = 14.0;
const PICK: f32 = 13.0;
const COLOR: Spec = Spec::new(FAST, EASE_OUT);

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct AuthOption {
    id: ElementId,
    icon: Option<IconName>,
    label: SharedString,
    pick: SharedString,
    disabled: bool,
    done: bool,
    chevron: bool,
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
            icon: Some(icon),
            label: label.into(),
            pick: pick.into(),
            disabled: false,
            done: false,
            chevron: true,
            theme: None,
            on_click: None,
        }
    }

    pub fn info(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon: None,
            chevron: false,
            ..Self::new(id, IconName::Next, label, body)
        }
    }

    pub fn action(
        id: impl Into<ElementId>,
        icon: IconName,
        label: impl Into<SharedString>,
        body: impl Into<SharedString>,
    ) -> Self {
        Self {
            chevron: false,
            ..Self::new(id, icon, label, body)
        }
    }

    pub fn done(mut self, done: bool) -> Self {
        self.done = done;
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
        let interactive = self.on_click.is_some() && !self.disabled;
        let lit = *hover.read(cx) && interactive && !self.done;
        let bg = ease_color(
            child(&self.id, "bg"),
            theme.color(if self.done {
                ColorToken::Success100
            } else if lit {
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
            if self.done {
                mix(
                    theme.color(ColorToken::Success100),
                    theme.color(ColorToken::Success500),
                    0.4,
                )
            } else {
                theme.color(if lit {
                    ColorToken::BorderStrong
                } else {
                    ColorToken::Border
                })
            },
            COLOR,
            window,
            cx,
        );
        let handle = focus(&self.id, window, cx);
        let keyboard = handle.is_focused(window) && window.last_input_was_keyboard();
        let on_click = self.on_click.filter(|_| !self.disabled);
        let tile = self.icon.map(|icon| {
            let (icon, color, bg) = if self.done {
                (IconName::Check, ColorToken::Success500, None)
            } else {
                (icon, ColorToken::FgMuted, Some(ColorToken::BgSunken))
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(TILE))
                .when_some(bg, |el, bg| el.face(Face::new(theme.color(bg))))
                .child(Icon::hidden(icon).size(ICON).color(theme.color(color)))
        });
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(GAP))
            .w_full()
            .p(px(PAD))
            .face(Face::new(bg).edge(border))
            .when(interactive || self.disabled, |el| {
                el.role(Role::Button).aria_label(self.label.clone())
            })
            .when(!interactive && !self.disabled, |el| {
                el.role(Role::Group).aria_label(self.label.clone())
            })
            .aria_description(self.pick.clone())
            .when(self.disabled, |el| el.opacity(0.5).cursor_not_allowed())
            .when(interactive, |el| {
                el.cursor_pointer()
                    .track_focus(&handle.clone().tab_index(0).tab_stop(true))
            })
            .on_hover(set_hover(hover))
            .when_some(on_click, |el, on_click| {
                el.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .children(tile)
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
            .when(self.chevron, |el| {
                el.child(
                    Icon::hidden(IconName::Next)
                        .size(CHEVRON)
                        .color(theme.color(ColorToken::FgFaint)),
                )
            })
            .when(keyboard && interactive, |el| {
                el.child(face::ring(
                    1.0,
                    RING_WIDTH,
                    theme.color(ColorToken::FocusRing),
                ))
            })
    }
}
