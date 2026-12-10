use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
};

use crate::choice::{child, hovered, set_hover};
use crate::icons::{Icon, IconName};
use crate::motion::{EASE_OUT, FAST, Spec, ease_color};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL_COMPACT};

const HEIGHT: f32 = 32.0;
const PAD_X: f32 = 10.0;
const GAP: f32 = 6.0;
const FONT: f32 = 13.0;
const ICON: f32 = 16.0;
const CHEVRON: f32 = 14.0;
const RING: f32 = 2.0;
const RING_OFFSET: f32 = 2.0;
const COLOR: Spec = Spec::new(FAST, EASE_OUT);

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct LanguageTrigger {
    id: ElementId,
    label: SharedString,
    accessible: SharedString,
    open: bool,
    focus: Option<FocusHandle>,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl LanguageTrigger {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        accessible: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            accessible: accessible.into(),
            open: false,
            focus: None,
            theme: None,
            on_click: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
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

impl RenderOnce for LanguageTrigger {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let hover = hovered(&self.id, window, cx);
        let lit = *hover.read(cx) || self.open;
        let bg = ease_color(
            child(&self.id, "bg"),
            if lit {
                theme.color(ColorToken::Surface)
            } else {
                theme.color(ColorToken::Surface).alpha(0.0)
            },
            COLOR,
            window,
            cx,
        );
        let border = ease_color(
            child(&self.id, "border"),
            if lit {
                theme.color(ColorToken::Border)
            } else {
                theme.color(ColorToken::Border).alpha(0.0)
            },
            COLOR,
            window,
            cx,
        );
        let ink = ease_color(
            child(&self.id, "ink"),
            theme.color(if lit {
                ColorToken::Fg
            } else {
                ColorToken::FgMuted
            }),
            COLOR,
            window,
            cx,
        );
        let ring = self
            .focus
            .as_ref()
            .is_some_and(|f| f.is_focused(window) && window.last_input_was_keyboard());
        let on_click = self.on_click;
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .h(px(HEIGHT))
            .px(px(PAD_X))
            .rounded(px(RADIUS_CONTROL_COMPACT))
            .border_1()
            .border_color(border)
            .bg(bg)
            .text_color(ink)
            .font_family(FONT_SANS.name)
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(self.accessible)
            .aria_expanded(self.open)
            .when_some(self.focus, |el, focus| {
                el.track_focus(&focus.tab_stop(true))
            })
            .on_hover(set_hover(hover))
            .when_some(on_click, |el, on_click| {
                el.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .child(Icon::hidden(IconName::Language).size(ICON).color(ink))
            .child(div().whitespace_nowrap().child(self.label))
            .child(Icon::hidden(IconName::ChevronDown).size(CHEVRON).color(ink))
            .when(ring, |el| {
                let reach = 1.0 + RING_OFFSET + RING;
                el.child(
                    div()
                        .absolute()
                        .top(px(-reach))
                        .left(px(-reach))
                        .right(px(-reach))
                        .bottom(px(-reach))
                        .rounded(px(RADIUS_CONTROL_COMPACT + RING_OFFSET + RING))
                        .border(px(RING))
                        .border_color(theme.color(ColorToken::FocusRing)),
                )
            })
    }
}
