use std::time::Duration;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::TextareaState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement, Render, Styled, Text, Window, div,
};
use thelemail_core::trust::format::fingerprint_hex;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::field::TextArea;
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;
use zeroize::Zeroizing;

use super::{mono, text};
use crate::secure::{self, CaptureGuard};
use crate::settings::ceremony::error_line;

const COPIED_FOR: Duration = Duration::from_millis(1600);

pub struct KeyReveal {
    armored: Zeroizing<String>,
    fingerprint: String,
    file_name: String,
    area: Entity<TextareaState>,
    saved: bool,
    copied: bool,
    error: Option<&'static str>,
    _guard: CaptureGuard,
}

pub fn file_name(prefix: &str, email: &str) -> String {
    let mut slug = String::new();
    let mut gap = false;
    for c in email.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
            gap = false;
        } else if !gap {
            slug.push('-');
            gap = true;
        }
    }
    format!("{prefix}-{slug}.asc")
}

impl KeyReveal {
    pub fn new(
        armored: Zeroizing<String>,
        fingerprint: String,
        file_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let area = cx.new(|cx| TextareaState::new(window, cx));
        area.update(cx, |state, cx| {
            state.set_value(armored.as_str(), window, cx)
        });
        Self {
            armored,
            fingerprint,
            file_name,
            area,
            saved: false,
            copied: false,
            error: None,
            _guard: CaptureGuard::new(window),
        }
    }

    pub fn saved(&self) -> bool {
        self.saved
    }

    pub fn wipe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.area
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.armored = Zeroizing::new(String::new());
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if !secure::copy_secret(&self.armored, cx) {
            self.error = Some(m::settings_forwarding_copy_failed());
            cx.notify();
            return;
        }
        self.copied = true;
        self.saved = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_new_path(&secure::default_directory(), Some(&self.file_name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(m::recovery_start_save_failed());
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(body) = this.update(cx, |this, _| this.armored.clone()) else {
                return;
            };
            let written = cx
                .background_executor()
                .spawn(async move { secure::write_private(&path, body.as_bytes()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match written {
                    Ok(()) => {
                        this.saved = true;
                        this.error = None;
                    }
                    Err(err) => {
                        tracing::warn!("delegate key: saving the private key failed: {err}");
                        this.error = Some(m::recovery_start_save_failed());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for KeyReveal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let copy = cx.weak_entity();
        let save = cx.weak_entity();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                        "delegate-key-fingerprint-label".into(),
                        m::settings_forwarding_fingerprint().into(),
                    )))
                    .child(mono(12.0, ColorToken::Fg, theme).child(Text::new(
                        "delegate-key-fingerprint".into(),
                        fingerprint_hex(&self.fingerprint).into(),
                    ))),
            )
            .child(
                div().h(px(170.0)).child(
                    TextArea::new("delegate-key-block", &self.area)
                        .mono()
                        .read_only(true)
                        .label(m::settings_key_block_aria())
                        .theme(theme),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Button::new("delegate-key-copy")
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Copy)
                            .label(if self.copied {
                                m::common_copied()
                            } else {
                                m::common_copy()
                            })
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = copy.update(cx, |this, cx| this.copy(cx));
                            }),
                    )
                    .child(
                        Button::new("delegate-key-save")
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Download)
                            .label(m::settings_forwarding_download())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = save.update(cx, |this, cx| this.save(window, cx));
                            }),
                    ),
            )
            .when_some(self.error, |el, error| {
                el.child(error_line("delegate-key-error", error, theme))
            })
    }
}
