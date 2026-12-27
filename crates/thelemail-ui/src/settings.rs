use crate::face::{Face, FaceExt as _, FaceHoverExt as _};
use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::base::Link as LinkRoot;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled,
    Text, Window, div, relative,
};
use thelemail_i18n::m;

use crate::icons::{IconName, glyph};
use crate::spotlight;
use crate::text::TextTokens as _;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

pub const CONTENT_MAX: f32 = 800.0;
pub const CONTENT_PAD_X: f32 = 38.0;
pub const CONTENT_PAD_TOP: f32 = 28.0;
pub const CONTENT_PAD_BOTTOM: f32 = 120.0;
pub const CARD_GAP: f32 = 31.0;
pub const TITLE_GAP: f32 = 23.0;
pub const LEDE_GAP: f32 = 7.0;
const CARD_HEAD_FONT: f32 = 16.0;
const CARD_HEAD_WEIGHT: f32 = 660.0;
const CARD_HEAD_H: f32 = 32.0;
const NOTE_PAD_X: f32 = 14.0;
const ROW_MIN_H: f32 = 56.0;
const ROW_PAD_Y: f32 = 13.0;
const ROW_GAP: f32 = 18.0;
const ROW_TITLE: f32 = 14.75;
const ROW_TITLE_WEIGHT: f32 = 555.0;
const ROW_DESC: f32 = 13.5;
const ROW_DESC_MAX: f32 = 400.0;
const TITLE_FONT: f32 = 26.0;
const TITLE_MONO_FONT: f32 = 20.0;
const TITLE_WEIGHT: f32 = 665.0;
const PARENT_FONT: f32 = 13.5;
const TILE: f32 = 40.0;
const TILE_ICON: f32 = 18.0;

fn sized(size: f32) -> gpui_kit::Pixels {
    px(size * FONT_SANS.size_adjust)
}

#[derive(IntoElement)]
pub struct SettingsTitle {
    title: SharedString,
    code: bool,
    parent: Option<(SharedString, Activate)>,
    theme: Option<Theme>,
}

impl SettingsTitle {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            code: false,
            parent: None,
            theme: None,
        }
    }

    pub fn code(mut self, code: bool) -> Self {
        self.code = code;
        self
    }

    pub fn parent(
        mut self,
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.parent = Some((label.into(), Rc::new(on_click)));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for SettingsTitle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let parent = self.parent.map(|(label, on_click)| {
            LinkRoot::new("settings-parent")
                .accessibility_label(label.clone())
                .on_activate(move |event, window, cx| on_click(event, window, cx))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.0))
                .mb(px(7.0))
                .font_family(FONT_SANS.name)
                .text_size(sized(PARENT_FONT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.color(ColorToken::FgMuted))
                .hover(|el| el.text_color(theme.color(ColorToken::FgStrong)))
                .child(glyph(
                    IconName::Back,
                    px(14.0),
                    theme.color(ColorToken::FgMuted),
                ))
                .child(label)
        });
        div()
            .flex()
            .flex_col()
            .items_start()
            .children(parent)
            .child(
                div()
                    .id("settings-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(self.title.clone())
                    .w_full()
                    .line_height(relative(1.2))
                    .text_color(theme.color(ColorToken::FgStrong))
                    .map(|el| {
                        if self.code {
                            el.code(TITLE_MONO_FONT).font_weight(FontWeight::MEDIUM)
                        } else {
                            el.font_family(FONT_SANS.name)
                                .text_size(sized(TITLE_FONT))
                                .font_weight(FontWeight(TITLE_WEIGHT))
                        }
                    })
                    .child(self.title),
            )
    }
}

#[derive(IntoElement)]
pub struct SettingsCard {
    id: ElementId,
    danger: bool,
    title: Option<SharedString>,
    badge: Option<AnyElement>,
    rows: Vec<AnyElement>,
    theme: Option<Theme>,
}

impl SettingsCard {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            danger: false,
            title: None,
            badge: None,
            rows: Vec::new(),
            theme: None,
        }
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn badge(mut self, badge: impl IntoElement) -> Self {
        self.badge = Some(badge.into_any_element());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl ParentElement for SettingsCard {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements);
    }
}

impl RenderOnce for SettingsCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let mark = spotlight::mark(&self.id, theme, window, cx);
        let border = theme.color(ColorToken::BorderSoft);
        let heading = if self.danger {
            ColorToken::Danger700
        } else {
            ColorToken::FgStrong
        };
        let head = (self.title.is_some() || self.badge.is_some()).then(|| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .min_h(px(CARD_HEAD_H))
                .pb(px(8.0))
                .border_b_1()
                .border_color(border)
                .font_family(FONT_SANS.name)
                .text_size(sized(CARD_HEAD_FONT))
                .font_weight(FontWeight(CARD_HEAD_WEIGHT))
                .text_color(theme.color(heading))
                .when_some(self.title, |el, title| {
                    el.child(
                        div()
                            .id("title")
                            .role(Role::Heading)
                            .aria_level(3)
                            .aria_label(title.clone())
                            .child(title),
                    )
                })
                .children(self.badge)
        });
        let rows = self.rows.into_iter().enumerate().map(|(i, row)| {
            div()
                .when(i > 0, |el| el.border_t_1().border_color(border))
                .child(row)
        });
        div()
            .id(self.id)
            .relative()
            .flex()
            .flex_col()
            .children(mark)
            .children(head)
            .children(rows)
    }
}

#[derive(IntoElement)]
pub struct SettingsRow {
    id: ElementId,
    icon: Option<IconName>,
    title: Option<AnyElement>,
    description: Option<AnyElement>,
    extra: Vec<AnyElement>,
    control: Option<AnyElement>,
    theme: Option<Theme>,
}

impl SettingsRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            title: None,
            description: None,
            extra: Vec::new(),
            control: None,
            theme: None,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(Text::new("title".into(), title.into()).into_any_element());
        self
    }

    pub fn title_content(mut self, title: impl IntoElement) -> Self {
        self.title = Some(title.into_any_element());
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description =
            Some(Text::new("description".into(), description.into()).into_any_element());
        self
    }

    pub fn description_content(mut self, description: impl IntoElement) -> Self {
        self.description = Some(description.into_any_element());
        self
    }

    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl ParentElement for SettingsRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.extra.extend(elements);
    }
}

impl RenderOnce for SettingsRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let mark = spotlight::mark(&self.id, theme, window, cx);
        let tile = self.icon.map(|icon| {
            div()
                .flex_none()
                .size(px(TILE))
                .face(Face::new(theme.color(ColorToken::BgSunken)))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph(icon, px(TILE_ICON), theme.color(ColorToken::FgMuted)))
        });
        div()
            .id(self.id)
            .relative()
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .min_h(px(ROW_MIN_H))
            .py(px(ROW_PAD_Y))
            .font_family(FONT_SANS.name)
            .children(mark)
            .children(tile)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .when_some(self.title, |el, title| {
                        el.child(
                            div()
                                .text_size(sized(ROW_TITLE))
                                .font_weight(FontWeight(ROW_TITLE_WEIGHT))
                                .text_color(theme.color(ColorToken::FgStrong))
                                .child(title),
                        )
                    })
                    .when_some(self.description, |el, description| {
                        el.child(
                            div()
                                .max_w(px(ROW_DESC_MAX))
                                .text_size(sized(ROW_DESC))
                                .line_height(relative(1.45))
                                .text_color(theme.color(ColorToken::FgMuted))
                                .child(description),
                        )
                    })
                    .children(self.extra),
            )
            .when_some(self.control, |el, control| {
                el.child(div().flex_none().child(control))
            })
    }
}

const STEP_DOT: f32 = 24.0;
const STEP_FONT: f32 = 11.5;
const STEP_LINE_MIN: f32 = 14.0;

#[derive(IntoElement)]
pub struct CeremonySteps {
    id: ElementId,
    labels: Vec<SharedString>,
    current: usize,
    danger: bool,
    compact: bool,
    theme: Option<Theme>,
}

impl CeremonySteps {
    pub fn new(
        id: impl Into<ElementId>,
        labels: impl IntoIterator<Item = impl Into<SharedString>>,
        current: usize,
    ) -> Self {
        Self {
            id: id.into(),
            labels: labels.into_iter().map(Into::into).collect(),
            current,
            danger: false,
            compact: false,
            theme: None,
        }
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl RenderOnce for CeremonySteps {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let total = self.labels.len();
        let current = self.current;
        let steps = self.labels.into_iter().enumerate().map(|(i, label)| {
            let done = i < current;
            let on = i == current;
            let (dot_bg, dot_fg) = if done {
                (ColorToken::Success500, ColorToken::PrimaryFg)
            } else if on && self.danger {
                (ColorToken::Danger700, ColorToken::PrimaryFg)
            } else if on {
                (ColorToken::Primary, ColorToken::PrimaryFg)
            } else {
                (ColorToken::BorderStrong, ColorToken::FgMuted)
            };
            let dot = div()
                .flex_none()
                .size(px(STEP_DOT))
                .rounded_full()
                .bg(theme.color(dot_bg))
                .text_color(theme.color(dot_fg))
                .flex()
                .items_center()
                .justify_center()
                .font_family(crate::tokens::FONT_MONO.name)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .map(|el| {
                    if done {
                        el.child(glyph(
                            IconName::Check,
                            px(13.0),
                            theme.color(ColorToken::PrimaryFg),
                        ))
                    } else {
                        el.child(SharedString::from((i + 1).to_string()))
                    }
                });
            let last = i + 1 == total;
            let state = if done {
                format!(", {}", m::settings_step_completed())
            } else if on {
                format!(", {}", m::desktop_a11y_step_current())
            } else {
                String::new()
            };
            div()
                .id(ElementId::NamedInteger("step".into(), i as u64))
                .role(Role::ListItem)
                .aria_label(format!("{}: {label}{state}", m::auth_step_of(i + 1, total)))
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(!last, |el| el.flex_1().min_w_0())
                .when(last, |el| el.flex_none())
                .child(dot)
                .when(!self.compact, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_family(FONT_SANS.name)
                            .text_size(sized(STEP_FONT))
                            .font_weight(if on {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(theme.color(if on {
                                ColorToken::FgStrong
                            } else {
                                ColorToken::FgMuted
                            }))
                            .child(label),
                    )
                })
                .when(!last, |el| {
                    el.child(
                        div()
                            .flex_1()
                            .min_w(px(STEP_LINE_MIN))
                            .h(px(1.0))
                            .mx(px(4.0))
                            .bg(theme.color(if done {
                                ColorToken::Success500
                            } else {
                                ColorToken::BorderStrong
                            })),
                    )
                })
        });
        div()
            .id(self.id)
            .role(Role::List)
            .w_full()
            .flex()
            .items_center()
            .children(steps)
    }
}

#[derive(IntoElement)]
pub struct SettingsNote {
    id: ElementId,
    warn: bool,
    icon: IconName,
    children: Vec<AnyElement>,
    theme: Option<Theme>,
}

impl SettingsNote {
    pub fn new(id: impl Into<ElementId>, icon: IconName) -> Self {
        Self {
            id: id.into(),
            warn: false,
            icon,
            children: Vec::new(),
            theme: None,
        }
    }

    pub fn warn(mut self) -> Self {
        self.warn = true;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }
}

impl ParentElement for SettingsNote {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for SettingsNote {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let (bg, fg) = if self.warn {
            (ColorToken::Warning100, ColorToken::Warning700)
        } else {
            (ColorToken::BgSunken, ColorToken::FgMuted)
        };
        div()
            .id(self.id)
            .flex()
            .items_start()
            .gap(px(8.0))
            .my(px(12.0))
            .px(px(NOTE_PAD_X))
            .py(px(11.0))
            .face(Face::new(theme.color(bg)))
            .font_family(FONT_SANS.name)
            .text_size(sized(12.5))
            .line_height(relative(1.45))
            .text_color(theme.color(fg))
            .child(
                div()
                    .flex_none()
                    .pt(px(2.0))
                    .child(glyph(self.icon, px(13.0), theme.color(fg))),
            )
            .child(div().flex_1().min_w_0().children(self.children))
    }
}

type Activate = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct UpgradeNudge {
    id: ElementId,
    title: SharedString,
    description: SharedString,
    theme: Option<Theme>,
    on_click: Option<Activate>,
}

impl UpgradeNudge {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: description.into(),
            theme: None,
            on_click: None,
        }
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

impl RenderOnce for UpgradeNudge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let focus: FocusHandle = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ring = focus.is_focused(window) && window.last_input_was_keyboard();
        let (edge, lift) = (
            theme.color(ColorToken::Pine500),
            theme.color(ColorToken::BgRaised),
        );
        let group = SharedString::from(format!("{}-nudge", self.id));
        let arrow = theme.color(ColorToken::Pine700);
        LinkRoot::new(self.id)
            .group(group.clone())
            .accessibility_label(self.title.clone())
            .when_some(self.on_click, |link, on_click| {
                link.on_activate(move |event, window, cx| on_click(event, window, cx))
            })
            .cursor_pointer()
            .w_full()
            .flex()
            .items_center()
            .gap(px(14.0))
            .px(px(18.0))
            .py(px(15.0))
            .face_hover(
                Face::new(theme.color(ColorToken::Surface)).edge(theme.color(if ring {
                    ColorToken::FocusRing
                } else {
                    ColorToken::Border
                })),
                lift,
                edge,
            )
            .child(
                div()
                    .flex_none()
                    .size(px(TILE))
                    .face(Face::new(theme.color(ColorToken::Pine100)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(glyph(
                        IconName::Sparkles,
                        px(TILE_ICON),
                        theme.color(ColorToken::Pine700),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .font_family(FONT_SANS.name)
                    .child(
                        div()
                            .text_size(sized(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(Text::new("title".into(), self.title)),
                    )
                    .child(
                        div()
                            .text_size(sized(12.0))
                            .line_height(relative(1.5))
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new("description".into(), self.description)),
                    ),
            )
            .child(
                glyph(IconName::Right, px(16.0), theme.color(ColorToken::FgFaint))
                    .group_hover(group, move |style| style.text_color(arrow)),
            )
    }
}
