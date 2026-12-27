use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::a11y::{KeyRingExt as _, keyed_focus};
use crate::face::FaceHoverExt as _;
use crate::icons::{IconName, glyph};
use crate::text::TextTokens as _;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};
use crate::zoom::px;

const HEIGHT: f32 = 34.0;
const PAD: f32 = 10.0;
const GAP: f32 = 10.0;
const ICON: f32 = 16.0;
const LABEL: f32 = 13.5;
const HINT: f32 = 12.0;

type Activate = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct PopoverItem {
    id: ElementId,
    label: SharedString,
    icon: Option<IconName>,
    hint: Option<SharedString>,
    expanded: Option<bool>,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl PopoverItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            hint: None,
            expanded: None,
            theme: None,
            on_click: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for PopoverItem {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let focus = keyed_focus(
            ElementId::NamedChild(self.id.clone().into(), "focus".into()),
            window,
            cx,
        );
        let spoken = match &self.hint {
            Some(hint) => format!("{}, {hint}", self.label).into(),
            None => self.label.clone(),
        };
        div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(spoken)
            .when_some(self.expanded, |el, open| el.aria_expanded(open))
            .key_ring(&focus.tab_index(0), RADIUS_CONTROL, &theme)
            .flex()
            .items_center()
            .gap(px(GAP))
            .w_full()
            .min_h(px(HEIGHT))
            .px(px(PAD))
            .quiet(theme.color(ColorToken::GhostHover))
            .cursor_pointer()
            .when_some(self.on_click, |el, on_click| {
                el.on_click(move |_, window, cx| on_click(window, cx))
            })
            .when_some(self.icon, |el, icon| {
                el.child(glyph(icon, px(ICON), theme.color(ColorToken::FgMuted)))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(FONT_SANS.name)
                    .text_size(px(LABEL * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::Fg))
                    .child(self.label),
            )
            .when_some(self.hint, |el, hint| {
                el.child(
                    div()
                        .flex_none()
                        .figures(HINT)
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(hint),
                )
            })
    }
}
