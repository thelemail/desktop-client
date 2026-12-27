use crate::zoom::px;
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Styled, Window, div,
};

use super::Button;
use crate::overlay::DropdownMenu;
use crate::theme::{ActiveTokens, Theme};

const GAP: f32 = 4.0;

#[derive(IntoElement)]
pub struct SplitButton {
    id: ElementId,
    main: Button,
    menu: Button,
    dropdown: Option<DropdownMenu>,
    theme: Option<Theme>,
}

impl SplitButton {
    pub fn new(id: impl Into<ElementId>, main: Button, menu: Button) -> Self {
        Self {
            id: id.into(),
            main,
            menu: menu.caret(),
            dropdown: None,
            theme: None,
        }
    }

    pub fn dropdown(mut self, dropdown: DropdownMenu) -> Self {
        self.dropdown = Some(dropdown);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for SplitButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let menu = self.menu.theme(theme);
        div()
            .id(self.id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(GAP))
            .child(self.main.theme(theme))
            .child(match self.dropdown {
                Some(dropdown) => dropdown
                    .theme(theme)
                    .trigger(move |open, toggle, focus| {
                        menu.expanded(open)
                            .track_focus(&focus)
                            .on_click(move |_, window, cx| toggle(window, cx))
                    })
                    .into_any_element(),
                None => menu.into_any_element(),
            })
    }
}
