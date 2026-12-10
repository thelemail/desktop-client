use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Text, Window,
    div, relative,
};
use thelemail_core::trust::DirectoryFail;
use thelemail_i18n::m;
use thelemail_ui::button::Button;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Dialog, DialogSize, Tone};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL};

use super::{Disclose, disclose, mono, sans};

const KEY: f32 = 132.0;

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct DirectoryFailDialog {
    id: SharedString,
    open: bool,
    name: String,
    fail: DirectoryFail,
    on_edit: Option<Act>,
    on_retry: Option<Act>,
    on_cancel: Option<Act>,
    theme: Option<Theme>,
}

impl DirectoryFailDialog {
    pub fn new(id: impl Into<SharedString>, name: &str, fail: DirectoryFail) -> Self {
        Self {
            id: id.into(),
            open: true,
            name: if name.is_empty() {
                fail.address.clone()
            } else {
                name.to_owned()
            },
            fail,
            on_edit: None,
            on_retry: None,
            on_cancel: None,
            theme: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_edit_recipient(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_edit = Some(Rc::new(f));
        self
    }

    pub fn on_retry(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_retry = Some(Rc::new(f));
        self
    }

    pub fn on_cancel(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel = Some(Rc::new(f));
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    fn key(&self, name: &str) -> SharedString {
        format!("{}-{name}", self.id).into()
    }
}

fn fire(act: &Option<Act>, window: &mut Window, cx: &mut App) {
    if let Some(act) = act {
        act(window, cx);
    }
}

impl RenderOnce for DirectoryFailDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let tech = window.use_keyed_state(self.key("tech"), cx, |_, _| false);
        let what = window.use_keyed_state(self.key("what"), cx, |_, _| false);
        let (tech_open, what_open) = (*tech.read(cx), *what.read(cx));
        let flip = |state: gpui_kit::Entity<bool>| {
            move |window: &mut Window, cx: &mut App| {
                state.update(cx, |v, _| *v = !*v);
                window.refresh();
            }
        };
        let rows = self.fail.rows();
        let count = rows.len();
        let finding = div()
            .pl(px(14.0))
            .py(px(1.0))
            .border_l_2()
            .border_color(c(ColorToken::Danger500))
            .child(
                sans(11.0)
                    .mb(px(4.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(ColorToken::FgMuted))
                    .child(Text::new(
                        "found-cap".into(),
                        m::mail_dirfail_what_we_found().to_uppercase().into(),
                    )),
            )
            .child(
                sans(14.0)
                    .line_height(relative(1.55))
                    .text_color(c(ColorToken::Fg))
                    .child(Text::new("found".into(), self.fail.plain().into())),
            );
        let assure = sans(13.0)
            .flex()
            .items_start()
            .gap(px(9.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(c(ColorToken::Pine100))
            .text_color(c(ColorToken::Pine700))
            .line_height(relative(1.5))
            .child(
                div().flex_none().mt(px(2.0)).child(
                    Icon::hidden(IconName::Lock)
                        .size(14.0)
                        .color(c(ColorToken::Pine700)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::new("assure".into(), m::mail_dirfail_assure().into())),
            );
        let table = div()
            .mt(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(c(ColorToken::BorderSoft))
            .bg(c(ColorToken::BgRaised))
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                div()
                    .flex()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .when(i + 1 < count, |el| {
                        el.border_b_1().border_color(c(ColorToken::BorderSoft))
                    })
                    .child(
                        sans(12.0)
                            .flex_none()
                            .w(px(KEY))
                            .text_color(c(ColorToken::FgMuted))
                            .child(Text::new(("label", i).into(), row.label.into())),
                    )
                    .child(
                        mono(11.5)
                            .flex_1()
                            .min_w_0()
                            .line_height(relative(1.5))
                            .text_color(c(ColorToken::Fg))
                            .child(Text::new(("value", i).into(), row.value.into())),
                    )
            }));
        let tech_toggle = disclose(
            Disclose {
                id: self.key("tech-toggle"),
                label: m::mail_dirfail_show_details(),
                icon: if tech_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                trailing: false,
                open: tech_open,
                size: 13.0,
            },
            &theme,
            window,
            cx,
            flip(tech.clone()),
        );
        let what_toggle = disclose(
            Disclose {
                id: self.key("what-toggle"),
                label: m::mail_dirfail_what_is_this(),
                icon: if what_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                },
                trailing: false,
                open: what_open,
                size: 13.0,
            },
            &theme,
            window,
            cx,
            flip(what.clone()),
        );
        let explainer = Spans::new(&m::mail_dirfail_explainer()).text("explainer", &theme);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                sans(14.0)
                    .line_height(relative(1.5))
                    .text_color(c(ColorToken::FgMuted))
                    .child(Spans::new(&m::mail_dirfail_lede(&self.name)).text("lede", &theme)),
            )
            .child(finding)
            .child(assure)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(tech_toggle)
                    .when(tech_open, |el| el.child(div().w_full().child(table))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(what_toggle)
                    .when(what_open, |el| {
                        el.child(
                            sans(13.0)
                                .mt(px(8.0))
                                .line_height(relative(1.5))
                                .text_color(c(ColorToken::FgMuted))
                                .child(explainer),
                        )
                    }),
            );
        let (edit, retry, cancel, close) = (
            self.on_edit.clone(),
            self.on_retry.clone(),
            self.on_cancel.clone(),
            self.on_cancel.clone(),
        );
        Dialog::new(self.key("dialog"))
            .open(self.open)
            .alert(true)
            .close_button(false)
            .size(DialogSize::Wide)
            .tone(Tone::Danger)
            .icon(IconName::ShieldExclamation)
            .eyebrow(m::mail_dirfail_eyebrow())
            .title(m::mail_dirfail_title())
            .theme(theme)
            .child(body)
            .footer(
                Button::new(self.key("back"))
                    .label(m::mail_dirfail_back_to_draft())
                    .theme(theme)
                    .on_click(move |_, window, cx| fire(&cancel, window, cx)),
            )
            .footer(
                Button::new(self.key("retry"))
                    .tonal()
                    .icon(IconName::ArrowsRotate)
                    .label(m::common_retry())
                    .tooltip(m::mail_dirfail_retry_title())
                    .theme(theme)
                    .on_click(move |_, window, cx| fire(&retry, window, cx)),
            )
            .footer(
                Button::new(self.key("edit"))
                    .primary()
                    .icon(IconName::Pencil)
                    .label(m::mail_dirfail_edit_recipient())
                    .theme(theme)
                    .on_click(move |_, window, cx| fire(&edit, window, cx)),
            )
            .on_close(move |window, cx| fire(&close, window, cx))
    }
}
