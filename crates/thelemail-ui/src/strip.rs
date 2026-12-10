use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Text, Window, div, px,
    relative,
};

use crate::a11y::{FocusRingExt as _, KeyRingExt as _, keyed_focus};
use crate::button::{Button, Size};
use crate::icons::{Icon, IconName};
use crate::motion::{EASE, FAST, Spec, ease_color, mix};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL_COMPACT};

const PAD_X: f32 = 18.0;
const PAD_Y: f32 = 9.0;
const GAP: f32 = 8.0;
const FONT: f32 = 12.5;
const GLYPH: f32 = 14.0;
const FADE: Spec = Spec::new(FAST, EASE);

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripTone {
    Primary,
    Pine,
    Muted,
    Warn,
}

pub struct StripLook {
    pub bg: Hsla,
    pub hover: Option<Hsla>,
    pub fg: Hsla,
    pub icon: Hsla,
    pub strong: bool,
    pub centered: bool,
}

pub fn look(tone: StripTone, theme: &Theme) -> StripLook {
    let c = |t| theme.color(t);
    match tone {
        StripTone::Primary => StripLook {
            bg: c(ColorToken::Primary),
            hover: Some(c(ColorToken::PrimaryHover)),
            fg: c(ColorToken::PrimaryFg),
            icon: c(ColorToken::PrimaryFg),
            strong: true,
            centered: true,
        },
        StripTone::Pine => StripLook {
            bg: c(ColorToken::Pine100),
            hover: None,
            fg: c(ColorToken::Pine700),
            icon: c(ColorToken::Pine700),
            strong: false,
            centered: false,
        },
        StripTone::Muted => StripLook {
            bg: c(ColorToken::BgSunken),
            hover: None,
            fg: c(ColorToken::FgMuted),
            icon: c(ColorToken::FgFaint),
            strong: false,
            centered: false,
        },
        StripTone::Warn => StripLook {
            bg: mix(c(ColorToken::BgRaised), c(ColorToken::Brass500), 0.1),
            hover: None,
            fg: c(ColorToken::Brass700),
            icon: c(ColorToken::Brass600),
            strong: false,
            centered: false,
        },
    }
}

#[derive(IntoElement)]
pub struct Strip {
    id: ElementId,
    tone: StripTone,
    icon: IconName,
    text: SharedString,
    secondary: Option<(SharedString, Click)>,
    action: Option<(SharedString, Click)>,
    dismiss: Option<(SharedString, Click)>,
    on_click: Option<Click>,
    theme: Option<Theme>,
}

impl Strip {
    pub fn new(
        id: impl Into<ElementId>,
        tone: StripTone,
        icon: IconName,
        text: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            tone,
            icon,
            text: text.into(),
            secondary: None,
            action: None,
            dismiss: None,
            on_click: None,
            theme: None,
        }
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(f)));
        self
    }

    pub fn secondary(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.secondary = Some((label.into(), Rc::new(f)));
        self
    }

    pub fn dismiss(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.dismiss = Some((label.into(), Rc::new(f)));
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

impl RenderOnce for Strip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let look = look(self.tone, &theme);
        let hover = window
            .use_keyed_state(self.child_id("hover"), cx, |_, _| false)
            .clone();
        let hovered = *hover.read(cx) && self.on_click.is_some();
        let bg = ease_color(
            self.child_id("bg"),
            if hovered {
                look.hover.unwrap_or(look.bg)
            } else {
                look.bg
            },
            FADE,
            window,
            cx,
        );
        let secondary_focus = keyed_focus(self.child_id("secondary-focus"), window, cx);
        let action_focus = keyed_focus(self.child_id("action-focus"), window, cx);
        let strip_focus = keyed_focus(self.child_id("strip-focus"), window, cx);
        let link = |id: ElementId,
                    label: SharedString,
                    f: Click,
                    color: Hsla,
                    focus: &gpui_kit::FocusHandle| {
            div()
                .id(id)
                .track_focus(&focus.clone().tab_index(0))
                .key_ring(RADIUS_CONTROL_COMPACT, &theme)
                .aria_label(label.clone())
                .flex_none()
                .px(px(4.0))
                .py(px(2.0))
                .rounded(px(RADIUS_CONTROL_COMPACT))
                .font_weight(FontWeight(600.0))
                .text_color(color)
                .cursor_pointer()
                .hover(|el| el.bg(theme.color(ColorToken::BorderSoft)))
                .role(Role::Button)
                .on_click(move |e, w, cx| f(e, w, cx))
                .child(label)
        };
        let secondary = self
            .secondary
            .clone()
            .map(|(label, f)| {
                link(
                    self.child_id("secondary"),
                    label,
                    f,
                    look.fg,
                    &secondary_focus,
                )
                .ml_auto()
            });
        let action = self.action.clone().map(|(label, f)| {
            link(
                self.child_id("action"),
                label,
                f,
                theme.color(ColorToken::Pine700),
                &action_focus,
            )
            .when(self.secondary.is_none(), |el| el.ml_auto())
        });
        let lead_free = self.secondary.is_none() && self.action.is_none();
        let dismiss = self.dismiss.clone().map(|(label, f)| {
            div().flex_none().when(lead_free, |el| el.ml_auto()).child(
                Button::new(self.child_id("dismiss"))
                    .ghost()
                    .size(Size::IconXs)
                    .icon(IconName::Xmark)
                    .tooltip(label.clone())
                    .accessibility_label(label)
                    .theme(theme)
                    .on_click(move |e, w, cx| f(e, w, cx)),
            )
        });
        let on_click = self.on_click.clone();
        let clickable = on_click.is_some();
        div()
            .id(self.id.clone())
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .when(look.centered, |el| el.justify_center())
            .gap(px(GAP))
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .bg(bg)
            .border_b_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .font_family(FONT_SANS.name)
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .line_height(relative(1.35))
            .when(look.strong, |el| el.font_weight(FontWeight(600.0)))
            .text_color(look.fg)
            .when_some(on_click, |el, f| {
                el.cursor_pointer()
                    .role(Role::Button)
                    .aria_label(self.text.clone())
                    .focus_ring(&strip_focus, 0.0, window, cx)
                    .on_hover(move |h, _, cx| {
                        hover.update(cx, |s, cx| {
                            *s = *h;
                            cx.notify();
                        })
                    })
                    .on_click(move |e, w, cx| f(e, w, cx))
            })
            .child(Icon::hidden(self.icon).size(GLYPH).color(look.icon))
            .child(
                div()
                    .when(!look.centered, |el| el.flex_1())
                    .min_w_0()
                    .when(clickable, |el| el.child(self.text.clone()))
                    .when(!clickable, |el| {
                        el.child(Text::new("text".into(), self.text.clone()))
                    }),
            )
            .children(secondary)
            .children(action)
            .children(dismiss)
    }
}
