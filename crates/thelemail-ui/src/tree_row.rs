use crate::zoom::px;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontFeatures, FontWeight, Hsla,
    InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Transformation, Window, div, radians, relative,
};

use crate::icons::{Gesture, Icon, IconName, StateIcon, Tint};
use crate::motion::{BASE, EASE, EASE_OUT, FAST, Spec, animate, ease_color, mix, once};
use crate::nav_row::{HEIGHT_TOUCH, row_look};
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_XS};

const INDENT: f32 = 14.0;
const PAD_LEFT: f32 = 3.0;
const PAD_RIGHT: f32 = 3.0;
const LINK_PAD_X: f32 = 6.0;
const LINK_PAD_Y: f32 = 7.0;
const GAP: f32 = 11.0;
const ICON: f32 = 16.0;
const DOT: f32 = 9.0;
const CHEVRON_BOX: f32 = 22.0;
const CHEVRON_ICON: f32 = 14.0;
const CHEVRON_LEFT: f32 = 6.0;
const TRAILING_ROOM: f32 = 30.0;
const TRAILING_RIGHT: f32 = 6.0;
const FONT: f32 = 13.5;
const COUNT_FONT: f32 = 11.0;
const WEIGHT: f32 = 450.0;
const WEIGHT_ACTIVE: f32 = 560.0;
const WEIGHT_UNREAD: f32 = 600.0;
const FADE: Spec = Spec::new(FAST, EASE);
const DRAGGING: f32 = 0.45;
const DROP_LINE: f32 = 2.0;
const DROP_LINE_INSET: f32 = 8.0;
const DROP_LINE_RIGHT: f32 = 6.0;
const SETTLE_RISE: f32 = 4.0;

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Leading {
    Folder {
        open: bool,
        tint: Option<ColorToken>,
    },
    Dot(ColorToken),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropMark {
    Before,
    After,
    Inside,
}

#[derive(IntoElement)]
pub struct TreeRow {
    id: ElementId,
    label: SharedString,
    accessibility_label: Option<SharedString>,
    leading: Leading,
    depth: usize,
    level: usize,
    position: (usize, usize),
    expandable: bool,
    open: bool,
    count: Option<u64>,
    active: bool,
    touch: bool,
    tab_stop: bool,
    held: bool,
    dragging: bool,
    drop: Option<DropMark>,
    settle: Option<u64>,
    focus: FocusHandle,
    toggle_label: Option<SharedString>,
    trailing: Option<AnyElement>,
    on_click: Option<Handler>,
    on_toggle: Option<Handler>,
    theme: Option<Theme>,
}

impl TreeRow {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        leading: Leading,
        focus: &FocusHandle,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            accessibility_label: None,
            leading,
            depth: 0,
            level: 1,
            position: (1, 1),
            expandable: false,
            open: false,
            count: None,
            active: false,
            touch: false,
            tab_stop: false,
            held: false,
            dragging: false,
            drop: None,
            settle: None,
            focus: focus.clone(),
            toggle_label: None,
            trailing: None,
            on_click: None,
            on_toggle: None,
            theme: None,
        }
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn level(mut self, level: usize) -> Self {
        self.level = level;
        self
    }

    pub fn position(mut self, index: usize, of: usize) -> Self {
        self.position = (index + 1, of);
        self
    }

    pub fn expandable(mut self, open: bool, toggle_label: impl Into<SharedString>) -> Self {
        self.expandable = true;
        self.open = open;
        self.toggle_label = Some(toggle_label.into());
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

    pub fn touch(mut self, touch: bool) -> Self {
        self.touch = touch;
        self
    }

    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
        self
    }

    pub fn drop_mark(mut self, mark: Option<DropMark>) -> Self {
        self.drop = mark;
        self
    }

    pub fn settle(mut self, token: Option<u64>) -> Self {
        self.settle = token;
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

    pub fn on_toggle(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(f));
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

impl RenderOnce for TreeRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let hover = window
            .use_keyed_state(self.child_id("hover"), cx, |_, _| false)
            .clone();
        let hovered = *hover.read(cx);
        let focused = self.focus.contains_focused(window, cx);
        let keyboard = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let revealed = self.touch || hovered || focused || self.held;
        let look = row_look(self.active, hovered || self.held, self.count.is_some());
        let bg = ease_color(
            self.child_id("bg"),
            look.bg
                .map_or_else(Hsla::transparent_black, |t| theme.color(t)),
            FADE,
            window,
            cx,
        );
        let label_color = ease_color(
            self.child_id("label"),
            theme.color(look.label),
            FADE,
            window,
            cx,
        );
        let chevron_shown = self.expandable && revealed;
        let chevron = animate(
            self.child_id("chevron"),
            if chevron_shown { 1.0 } else { 0.0 },
            FADE,
            window,
            cx,
        );
        let turn = animate(
            self.child_id("turn"),
            if self.open { 1.0 } else { 0.0 },
            FADE,
            window,
            cx,
        );
        let trailing_shown = self.trailing.is_some() && (self.touch || revealed);
        let indent = self.depth as f32 * INDENT;

        let leading = match self.leading {
            Leading::Folder { open, tint } => {
                let tint = tint.unwrap_or(look.label);
                StateIcon::new(
                    self.child_id("icon"),
                    if open {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    },
                )
                .active_icon(IconName::FolderOpenSolid)
                .active(self.active)
                .gesture(Gesture::Drop)
                .size(ICON)
                .color(Tint::Token(tint))
                .into_any_element()
            }
            Leading::Dot(color) => div()
                .size(px(DOT))
                .rounded_full()
                .bg(theme.color(color))
                .into_any_element(),
        };
        let icon_slot = div()
            .size(px(ICON))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .opacity(1.0 - chevron.value)
            .child(leading);

        let count = (!trailing_shown || self.touch)
            .then_some(self.count)
            .flatten()
            .map(|count| {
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

        let toggle = self.on_toggle.clone();
        let chevron_el = self.expandable.then(|| {
            div()
                .id(self.child_id("toggle"))
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(CHEVRON_LEFT + indent))
                .flex()
                .items_center()
                .opacity(chevron.value)
                .child(
                    div()
                        .id(self.child_id("toggle-box"))
                        .size(px(CHEVRON_BOX))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_XS))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.color(ColorToken::BorderStrong)))
                        .role(Role::Button)
                        .when_some(self.toggle_label.clone(), |el, label| el.aria_label(label))
                        .on_click(move |event, window, cx| {
                            cx.stop_propagation();
                            if let Some(toggle) = toggle.as_ref() {
                                toggle(event, window, cx);
                            }
                        })
                        .child(
                            Icon::hidden(IconName::ChevronRight)
                                .size(CHEVRON_ICON)
                                .color(ColorToken::FgFaint)
                                .pose(Transformation::rotate(radians(
                                    turn.value * std::f32::consts::FRAC_PI_2,
                                ))),
                        ),
                )
        });

        let touch = self.touch;
        let trailing = self.trailing.take().map(|el| {
            div()
                .flex_none()
                .when(!touch, |d| {
                    d.absolute()
                        .top_0()
                        .bottom_0()
                        .right(px(TRAILING_RIGHT))
                        .flex()
                        .items_center()
                })
                .when(!trailing_shown, |d| d.invisible())
                .child(el)
        });

        let settled = self.settle.map_or(1.0, |token| {
            once(
                ElementId::NamedChild(self.child_id("settle").into(), token.to_string().into()),
                std::time::Duration::ZERO,
                BASE,
                EASE_OUT,
                window,
                cx,
            )
        });
        let lift = theme.color(ColorToken::Pine100);
        let bg = if settled < 1.0 {
            mix(lift, bg, settled)
        } else {
            bg
        };
        let opacity = if self.dragging {
            DRAGGING
        } else {
            DRAGGING + (1.0 - DRAGGING) * settled
        };
        let line_left = DROP_LINE_INSET + indent;
        let line = theme.color(ColorToken::Pine600);
        let drop_line = match self.drop {
            Some(DropMark::Before) => Some(
                div()
                    .absolute()
                    .left(px(line_left))
                    .right(px(DROP_LINE_RIGHT))
                    .top(px(-DROP_LINE / 2.0 - 0.5))
                    .h(px(DROP_LINE))
                    .rounded(px(DROP_LINE))
                    .bg(line),
            ),
            Some(DropMark::After) => Some(
                div()
                    .absolute()
                    .left(px(line_left))
                    .right(px(DROP_LINE_RIGHT))
                    .bottom(px(-DROP_LINE / 2.0 - 0.5))
                    .h(px(DROP_LINE))
                    .rounded(px(DROP_LINE))
                    .bg(line),
            ),
            _ => None,
        };
        let inside = self.drop == Some(DropMark::Inside);
        let bg = if inside { lift } else { bg };

        let (expandable, open, level, position, active, tab_stop) = (
            self.expandable,
            self.open,
            self.level,
            self.position,
            self.active,
            self.tab_stop,
        );
        let on_click = self.on_click.clone();
        let accessible = self
            .accessibility_label
            .clone()
            .unwrap_or_else(|| self.label.clone());
        div()
            .id(self.id.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(2.0))
            .pl(px(PAD_LEFT + indent))
            .pr(px(PAD_RIGHT))
            .when(touch, |el| el.min_h(px(HEIGHT_TOUCH)))
            .rounded(px(RADIUS_XS))
            .bg(bg)
            .opacity(opacity)
            .when(settled < 1.0, |el| {
                el.top(px(SETTLE_RISE * (1.0 - settled)))
            })
            .when(keyboard, |el| {
                el.border_2().border_color(theme.color(ColorToken::Pine600))
            })
            .on_hover(move |hovered, _, cx| {
                hover.update(cx, |state, cx| {
                    *state = *hovered;
                    cx.notify();
                });
            })
            .child(
                div()
                    .id(self.child_id("link"))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    .px(px(LINK_PAD_X))
                    .py(px(LINK_PAD_Y))
                    .when(keyboard, |el| {
                        el.px(px(LINK_PAD_X - 2.0)).py(px(LINK_PAD_Y - 2.0))
                    })
                    .when(trailing_shown && !touch, |el| el.pr(px(TRAILING_ROOM)))
                    .cursor_pointer()
                    .role(Role::TreeItem)
                    .aria_label(accessible)
                    .aria_level(level)
                    .aria_position_in_set(position.0)
                    .aria_size_of_set(position.1)
                    .aria_selected(active)
                    .when(expandable, |el| el.aria_expanded(open))
                    .track_focus(&self.focus.clone().tab_index(0).tab_stop(tab_stop))
                    .on_click(move |event, window, cx| {
                        if let Some(on_click) = on_click.as_ref() {
                            on_click(event, window, cx);
                        }
                    })
                    .child(icon_slot)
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
                            .text_color(label_color)
                            .child(self.label),
                    )
                    .children(count),
            )
            .children(chevron_el)
            .children(trailing)
            .children(drop_line)
    }
}
