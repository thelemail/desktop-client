use crate::zoom::px;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    relative,
};

use crate::avatar::Avatar;
use crate::icons::{Icon, IconName};
use crate::motion::{EASE, FAST, Spec, ease_color};
use crate::text::tabular;
use crate::theme::{ActiveTokens, Theme};
use crate::tokens::{ColorToken, FONT_MONO, FONT_SANS};

const PAD_X: f32 = 16.0;
const PAD_Y: f32 = 12.0;
const GAP: f32 = 12.0;
const AVATAR: f32 = 34.0;
const TO_FONT: f32 = 13.5;
const SUBJECT_FONT: f32 = 13.0;
const PREVIEW_FONT: f32 = 12.5;
const MONO_FONT: f32 = 11.0;
const TAG_FONT: f32 = 10.5;
const LINE_GAP: f32 = 2.0;
const META_GAP: f32 = 8.0;
const FADE: Spec = Spec::new(FAST, EASE);

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct QueueRow {
    id: ElementId,
    initials: SharedString,
    avatar: (ColorToken, ColorToken),
    to: SharedString,
    to_muted: bool,
    time: SharedString,
    time_tone: ColorToken,
    tag: SharedString,
    tag_tone: ColorToken,
    subject: SharedString,
    subject_muted: bool,
    preview: SharedString,
    preview_tone: ColorToken,
    attachments: Option<u32>,
    trailing: Option<AnyElement>,
    reveal: bool,
    active: bool,
    label: Option<SharedString>,
    on_click: Option<Click>,
    theme: Option<Theme>,
}

impl QueueRow {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            initials: SharedString::default(),
            avatar: (ColorToken::Brass100, ColorToken::Brass700),
            to: SharedString::default(),
            to_muted: false,
            time: SharedString::default(),
            time_tone: ColorToken::FgFaint,
            tag: SharedString::default(),
            tag_tone: ColorToken::Danger700,
            subject: SharedString::default(),
            subject_muted: false,
            preview: SharedString::default(),
            preview_tone: ColorToken::FgMuted,
            attachments: None,
            trailing: None,
            reveal: false,
            active: false,
            label: None,
            on_click: None,
            theme: None,
        }
    }

    pub fn avatar(
        mut self,
        initials: impl Into<SharedString>,
        bg: ColorToken,
        fg: ColorToken,
    ) -> Self {
        self.initials = initials.into();
        self.avatar = (bg, fg);
        self
    }

    pub fn to(mut self, to: impl Into<SharedString>, muted: bool) -> Self {
        self.to = to.into();
        self.to_muted = muted;
        self
    }

    pub fn time(mut self, time: impl Into<SharedString>, tone: ColorToken) -> Self {
        self.time = time.into();
        self.time_tone = tone;
        self
    }

    pub fn tag(mut self, tag: impl Into<SharedString>, tone: ColorToken) -> Self {
        self.tag = tag.into();
        self.tag_tone = tone;
        self
    }

    pub fn subject(mut self, subject: impl Into<SharedString>, muted: bool) -> Self {
        self.subject = subject.into();
        self.subject_muted = muted;
        self
    }

    pub fn preview(mut self, preview: impl Into<SharedString>, tone: ColorToken) -> Self {
        self.preview = preview.into();
        self.preview_tone = tone;
        self
    }

    pub fn attachments(mut self, count: u32) -> Self {
        self.attachments = (count > 0).then_some(count);
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn reveal_trailing_on_hover(mut self) -> Self {
        self.reveal = true;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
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

fn row_bg(active: bool, hovered: bool) -> ColorToken {
    match (active, hovered) {
        (true, _) => ColorToken::Pine100,
        (false, true) => ColorToken::BgSunken,
        (false, false) => ColorToken::Surface,
    }
}

fn line(size: f32) -> gpui_kit::Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .font_family(FONT_SANS.name)
        .text_size(px(size * FONT_SANS.size_adjust))
        .line_height(relative(1.4))
}

fn mono(size: f32) -> gpui_kit::Div {
    div()
        .flex_none()
        .font_family(FONT_MONO.name)
        .font_features(tabular())
        .text_size(px(size * FONT_MONO.size_adjust))
}

impl RenderOnce for QueueRow {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let hover = window
            .use_keyed_state(self.child_id("hover"), cx, |_, _| false)
            .clone();
        let focus = window
            .use_keyed_state(self.child_id("focus"), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let hovered = *hover.read(cx);
        let keyboard = focus.is_focused(window) && window.last_input_was_keyboard();
        let bg: Hsla = ease_color(
            self.child_id("bg"),
            c(row_bg(self.active, hovered)),
            FADE,
            window,
            cx,
        );
        let clickable = self.on_click.is_some();
        let shown = !self.reveal || hovered || keyboard || self.active;
        let time = mono(MONO_FONT)
            .text_color(c(self.time_tone))
            .child(self.time.clone());
        let attachments = self.attachments.map(|count| {
            mono(MONO_FONT)
                .flex()
                .items_center()
                .gap(px(3.0))
                .text_color(c(ColorToken::FgMuted))
                .child(
                    Icon::hidden(IconName::Paperclip)
                        .size(14.0)
                        .color(c(ColorToken::FgFaint)),
                )
                .child(count.to_string())
        });
        let trailing = self
            .trailing
            .take()
            .map(|el| div().flex_none().when(!shown, |d| d.opacity(0.0)).child(el));
        let meta = (attachments.is_some() || trailing.is_some()).then(|| {
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(META_GAP))
                .children(attachments)
                .children(trailing)
        });
        let on_click = self.on_click.clone();
        div()
            .id(self.id.clone())
            .flex()
            .items_start()
            .gap(px(GAP))
            .px(px(PAD_X))
            .py(px(PAD_Y))
            .border_b_1()
            .border_color(c(ColorToken::Border))
            .bg(bg)
            .when(keyboard, |el| {
                el.border_2()
                    .border_color(c(ColorToken::Pine600))
                    .px(px(PAD_X - 2.0))
                    .py(px(PAD_Y - 2.0))
            })
            .when(clickable, |el| {
                el.cursor_pointer()
                    .role(Role::Button)
                    .track_focus(&focus.tab_index(0).tab_stop(true))
                    .on_click(move |event, window, cx| {
                        if let Some(on_click) = on_click.as_ref() {
                            on_click(event, window, cx);
                        }
                    })
            })
            .when_some(self.label.clone(), |el, label| el.aria_label(label))
            .aria_selected(self.active)
            .on_hover(move |hovered, _, cx| {
                hover.update(cx, |state, cx| {
                    *state = *hovered;
                    cx.notify();
                });
            })
            .child(
                Avatar::new(self.child_id("avatar"), self.initials.clone(), 0)
                    .size(AVATAR)
                    .tones(self.avatar.0, self.avatar.1)
                    .theme(theme),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(LINE_GAP))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                line(TO_FONT)
                                    .font_weight(FontWeight(600.0))
                                    .text_color(c(if self.to_muted {
                                        ColorToken::FgMuted
                                    } else {
                                        ColorToken::FgStrong
                                    }))
                                    .child(self.to.clone()),
                            )
                            .child(time),
                    )
                    .child(
                        line(SUBJECT_FONT)
                            .flex()
                            .items_baseline()
                            .gap(px(4.0))
                            .child(
                                mono(TAG_FONT)
                                    .text_color(c(self.tag_tone))
                                    .child(self.tag.clone()),
                            )
                            .child(
                                line(SUBJECT_FONT)
                                    .flex_1()
                                    .text_color(c(if self.subject_muted {
                                        ColorToken::FgMuted
                                    } else {
                                        ColorToken::FgStrong
                                    }))
                                    .child(self.subject.clone()),
                            ),
                    )
                    .child(
                        line(PREVIEW_FONT)
                            .text_color(c(self.preview_tone))
                            .child(self.preview.clone()),
                    ),
            )
            .children(meta)
    }
}
