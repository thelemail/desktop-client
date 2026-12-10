use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, ParentElement, RenderOnce,
    SharedString, Styled, Window, div, relative,
};

use super::card::CARD_WIDTH;
use crate::feedback::Link;
use crate::icons::{Icon, IconName};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, RADIUS_PANEL};

const GAP: f32 = 10.0;
const PAD_Y: f32 = 9.0;
const PAD_LEFT: f32 = 10.0;
const PAD_RIGHT: f32 = 12.0;
const FONT: f32 = 13.0;
const ARROW: f32 = 15.0;

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SignedInStrip {
    id: ElementId,
    avatar: Option<AnyElement>,
    text: AnyElement,
    action: SharedString,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl SignedInStrip {
    pub fn new(
        id: impl Into<ElementId>,
        text: impl IntoElement,
        action: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            avatar: None,
            text: text.into_any_element(),
            action: action.into(),
            theme: None,
            on_click: None,
        }
    }

    pub fn avatar(mut self, avatar: impl IntoElement) -> Self {
        self.avatar = Some(avatar.into_any_element());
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

impl RenderOnce for SignedInStrip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let on_click = self.on_click;
        let link_id = ElementId::NamedChild(self.id.clone().into(), "go".into());
        div()
            .w(px(CARD_WIDTH))
            .max_w_full()
            .flex()
            .items_center()
            .gap(px(GAP))
            .pt(px(PAD_Y))
            .pb(px(PAD_Y))
            .pl(px(PAD_LEFT))
            .pr(px(PAD_RIGHT))
            .bg(theme.color(ColorToken::Surface))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .rounded(px(RADIUS_PANEL))
            .font_family(FONT_SANS.name)
            .text_size(px(FONT * FONT_SANS.size_adjust))
            .line_height(relative(1.3))
            .children(self.avatar.map(|a| div().flex_none().child(a)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(self.text),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(5.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Link::new(link_id, self.action).theme(theme).when_some(
                        on_click,
                        |link, on_click| {
                            link.on_click(move |event, window, cx| on_click(event, window, cx))
                        },
                    ))
                    .child(
                        Icon::hidden(IconName::ArrowRight)
                            .size(ARROW)
                            .color(theme.color(ColorToken::Link)),
                    ),
            )
    }
}
