use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Text, Window, div, relative,
};
use thelemail_core::trust::{ExternalKeyChange, KeyChange};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Dialog, Tone};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, RADIUS_CONTROL};

use super::{disclose, mono, sans};

const KEY: f32 = 118.0;

type Act = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct TofuDialog {
    id: SharedString,
    open: bool,
    name: String,
    previous_fingerprint: Option<String>,
    previous_last_seen: Option<String>,
    previous_first_seen: Option<String>,
    current_fingerprint: String,
    shared: bool,
    post_quantum_lost: bool,
    on_send: Option<Act>,
    on_cancel: Option<Act>,
    theme: Option<Theme>,
}

impl TofuDialog {
    pub fn key_change(id: impl Into<SharedString>, name: &str, block: &KeyChange) -> Self {
        Self {
            id: id.into(),
            open: true,
            name: if name.is_empty() {
                block.address.clone()
            } else {
                name.to_owned()
            },
            previous_fingerprint: block.previous_fingerprint.clone(),
            previous_last_seen: block.previous_last_seen.clone(),
            previous_first_seen: None,
            current_fingerprint: block.current_fingerprint.clone(),
            shared: block.shared,
            post_quantum_lost: block.post_quantum_lost,
            on_send: None,
            on_cancel: None,
            theme: None,
        }
    }

    pub fn external(id: impl Into<SharedString>, name: &str, block: &ExternalKeyChange) -> Self {
        Self {
            id: id.into(),
            open: true,
            name: if name.is_empty() {
                block.address.clone()
            } else {
                name.to_owned()
            },
            previous_fingerprint: block.previous_fingerprint.clone(),
            previous_last_seen: None,
            previous_first_seen: block.previous_first_seen.clone(),
            current_fingerprint: block.current_fingerprint.clone(),
            shared: false,
            post_quantum_lost: false,
            on_send: None,
            on_cancel: None,
            theme: None,
        }
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn on_send_anyway(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_send = Some(Rc::new(f));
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

impl RenderOnce for TofuDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = self.theme.unwrap_or(*cx.tokens());
        let c = |t| theme.color(t);
        let what = window.use_keyed_state(self.key("what"), cx, |_, _| false);
        let shown = *what.read(cx);
        let row = |id: &'static str, label: &'static str, value: String, fixed: bool, now: bool| {
            div()
                .id(id)
                .flex()
                .items_start()
                .gap(px(12.0))
                .px(px(13.0))
                .py(px(9.0))
                .when(!now, |el| {
                    el.border_b_1().border_color(c(ColorToken::Border))
                })
                .when(now, |el| el.bg(c(ColorToken::Brass100)))
                .child(
                    sans(12.0)
                        .flex_none()
                        .w(px(KEY))
                        .text_color(c(ColorToken::FgMuted))
                        .child(Text::new("label".into(), label.into())),
                )
                .child(
                    if fixed { mono(11.5) } else { sans(12.0) }
                        .flex_1()
                        .min_w_0()
                        .text_color(c(ColorToken::Fg))
                        .child(Text::new("value".into(), value.into())),
                )
        };
        let mut rows = div()
            .flex()
            .flex_col()
            .mb(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(c(ColorToken::Border))
            .overflow_hidden();
        if let Some(v) = self.previous_last_seen.clone() {
            rows = rows.child(row("last-seen", m::mail_tofu_last_seen(), v, false, false));
        }
        if let Some(v) = self.previous_first_seen.clone() {
            rows = rows.child(row(
                "first-seen",
                m::mail_tofu_first_seen(),
                v,
                false,
                false,
            ));
        }
        if let Some(v) = self.previous_fingerprint.clone() {
            rows = rows.child(row(
                "pinned",
                m::mail_tofu_previously_pinned(),
                v,
                true,
                false,
            ));
        }
        rows = rows.child(row(
            "now",
            m::mail_tofu_now(),
            self.current_fingerprint.clone(),
            true,
            true,
        ));
        let toggle = {
            let what = what.clone();
            move |window: &mut Window, cx: &mut App| {
                what.update(cx, |v, _| *v = !*v);
                window.refresh();
            }
        };
        let body = div()
            .flex()
            .flex_col()
            .child(rows)
            .when(self.post_quantum_lost, |el| {
                el.child(
                    sans(13.0)
                        .mb(px(12.0))
                        .line_height(relative(1.5))
                        .text_color(c(ColorToken::Fg))
                        .child(Text::new(
                            "post-quantum".into(),
                            m::desktop_tofu_post_quantum_lost().into(),
                        )),
                )
            })
            .child(
                div().flex().child(
                    disclose(
                        super::Disclose {
                            id: self.key("what-toggle"),
                            label: m::mail_tofu_what_changed(),
                            icon: if shown {
                                IconName::Collapse
                            } else {
                                IconName::Expand
                            },
                            trailing: true,
                            open: shown,
                            size: 12.5,
                        },
                        &theme,
                        window,
                        cx,
                        toggle,
                    )
                    .underline(),
                ),
            )
            .when(shown, |el| {
                el.child(
                    sans(13.0)
                        .mt(px(4.0))
                        .line_height(relative(1.5))
                        .text_color(c(ColorToken::FgMuted))
                        .child(Text::new(
                            "explainer".into(),
                            m::mail_tofu_explainer().into(),
                        )),
                )
            });
        let (send, cancel, close) = (
            self.on_send.clone(),
            self.on_cancel.clone(),
            self.on_cancel.clone(),
        );
        Dialog::new(self.key("dialog"))
            .open(self.open)
            .alert(true)
            .close_button(false)
            .tone(Tone::Warning)
            .icon(IconName::Passkey)
            .eyebrow(m::mail_tofu_eyebrow())
            .title(m::mail_tofu_title(&self.name))
            .description(if self.shared {
                m::mail_tofu_lede_shared()
            } else {
                m::mail_tofu_lede()
            })
            .theme(theme)
            .child(body)
            .footer(
                Button::new(self.key("cancel"))
                    .label(m::common_cancel())
                    .theme(theme)
                    .on_click(move |_, window, cx| fire(&cancel, window, cx)),
            )
            .footer(
                Button::new(self.key("send"))
                    .variant(Variant::Caution)
                    .icon(IconName::Sent)
                    .label(m::mail_tofu_send_anyway())
                    .theme(theme)
                    .on_click(move |_, window, cx| fire(&send, window, cx)),
            )
            .on_close(move |window, cx| fire(&close, window, cx))
    }
}
