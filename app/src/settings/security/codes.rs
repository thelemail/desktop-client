use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, FontWeight,
    IntoElement, ParentElement, Render, Styled, Text, Window, div,
};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{ConfirmDialog, Dialog, DialogSize};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_MD};
use thelemail_ui::zoom::px;
use zeroize::Zeroizing;

use crate::secure::{self, CaptureGuard};
use crate::settings::ceremony::CeremonyEvent;

pub const FILENAME: &str = "thelemail-backup-codes.txt";

pub fn file(codes: &[String], email: &str, generated: jiff::civil::Date) -> Zeroizing<String> {
    let mut lines = vec![
        "Thelemail two-factor backup codes".to_owned(),
        "=================================".to_owned(),
        String::new(),
        format!("Account:   {email}"),
        format!("Generated: {generated}"),
        String::new(),
        "Each code signs you in once if you lose your second factor:".to_owned(),
        String::new(),
    ];
    lines.extend(
        codes
            .iter()
            .enumerate()
            .map(|(i, code)| format!("  {:>2}. {code}", i + 1)),
    );
    lines.push(String::new());
    lines.push("Keep these offline. Anyone with a code and your password can sign in.".to_owned());
    lines.push(String::new());
    Zeroizing::new(lines.join("\n"))
}

fn today() -> jiff::civil::Date {
    jiff::tz::TimeZone::UTC
        .to_datetime(jiff::Timestamp::now())
        .date()
}

pub struct Codes {
    codes: Zeroizing<Vec<String>>,
    email: String,
    saved: bool,
    copy_failed: bool,
    save_failed: bool,
    _guard: CaptureGuard,
}

impl Codes {
    pub fn new(codes: Vec<String>, email: String, window: &mut Window) -> Self {
        Self {
            codes: Zeroizing::new(codes),
            email,
            saved: false,
            copy_failed: false,
            save_failed: false,
            _guard: CaptureGuard::new(window),
        }
    }

    pub fn saved(&self) -> bool {
        self.saved
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let text = Zeroizing::new(self.codes.join("\n"));
        let copied = secure::copy_secret(&text, cx);
        self.copy_failed = !copied;
        self.saved |= copied;
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_new_path(&secure::default_directory(), Some(FILENAME));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.save_failed = true;
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(body) = this.update(cx, |this, _| file(&this.codes, &this.email, today()))
            else {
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
                        this.save_failed = false;
                        this.copy_failed = false;
                    }
                    Err(err) => {
                        tracing::warn!("twofa: saving the backup codes failed: {err}");
                        this.save_failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn cell(index: usize, code: &str, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(RADIUS_MD))
        .bg(theme.color(ColorToken::BgSunken))
        .child(
            div()
                .w(px(18.0))
                .font_family(FONT_MONO.name)
                .text_size(px(11.0 * FONT_MONO.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    ElementId::Name(format!("backup-code-{index}-n").into()),
                    (index + 1).to_string().into(),
                )),
        )
        .child(
            div()
                .font_family(FONT_MONO.name)
                .text_size(px(13.0 * FONT_MONO.size_adjust))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.color(ColorToken::FgStrong))
                .child(Text::new(
                    ElementId::Name(format!("backup-code-{index}").into()),
                    code.to_owned().into(),
                )),
        )
        .into_any_element()
}

impl Render for Codes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let numbered: Vec<(usize, &String)> = self.codes.iter().enumerate().collect();
        let rows = numbered.chunks(2).map(|pair| {
            div().flex().gap(px(8.0)).children(
                pair.iter()
                    .map(|(index, code)| div().flex_1().child(cell(*index, code, theme))),
            )
        });
        let copy = this.clone();
        let save = this.clone();
        let error = if self.copy_failed {
            Some(m::settings_secret_copy_failed())
        } else if self.save_failed {
            Some(m::recovery_start_save_failed())
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().flex().flex_col().gap(px(8.0)).children(rows))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Button::new("backup-codes-copy")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .icon(IconName::Copy)
                            .label(m::common_copy())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = copy.update(cx, |this, cx| this.copy(cx));
                            }),
                    )
                    .child(
                        Button::new("backup-codes-save")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .icon(IconName::Download)
                            .label(m::settings_security_backup_download())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = save.update(cx, |this, cx| this.save(window, cx));
                            }),
                    )
                    .when(self.saved, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .font_family(FONT_SANS.name)
                                .text_size(px(12.5 * FONT_SANS.size_adjust))
                                .text_color(theme.color(ColorToken::Success700))
                                .child(
                                    Icon::hidden(IconName::Check)
                                        .size(13.0)
                                        .color(theme.color(ColorToken::Success700)),
                                )
                                .child(Text::new(
                                    "backup-codes-saved".into(),
                                    m::settings_security_backup_saved().into(),
                                )),
                        )
                    }),
            )
            .children(error.map(|text| {
                Status::new("backup-codes-error")
                    .tone(Tone::Bad)
                    .text(text)
                    .theme(theme)
            }))
    }
}

pub struct BackupCodesDialog {
    codes: Entity<Codes>,
    leaving: bool,
    _observe: gpui_kit::Subscription,
}

impl EventEmitter<CeremonyEvent> for BackupCodesDialog {}

impl BackupCodesDialog {
    pub fn new(
        codes: Vec<String>,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let codes = cx.new(|_| Codes::new(codes, email, window));
        let observe = cx.observe(&codes, |_, _, cx| cx.notify());
        Self {
            codes,
            leaving: false,
            _observe: observe,
        }
    }

    fn request_close(&mut self, cx: &mut Context<Self>) {
        if self.codes.read(cx).saved() {
            cx.emit(CeremonyEvent::Closed);
        } else {
            self.leaving = true;
            cx.notify();
        }
    }
}

pub fn leave_confirm(
    id: &'static str,
    text: &'static str,
    theme: Theme,
    stay: impl Fn(&mut Window, &mut App) + 'static,
    leave: impl Fn(&mut Window, &mut App) + 'static,
) -> ConfirmDialog {
    ConfirmDialog::new(
        id,
        m::settings_secret_leave_title(),
        m::settings_secret_leave_confirm(),
    )
    .open(true)
    .danger()
    .icon(IconName::TriangleExclamation)
    .cancel_label(m::settings_secret_leave_stay())
    .theme(theme)
    .child(div().child(Text::new("desc".into(), text.into())))
    .on_confirm(leave)
    .on_close(stay)
}

impl Render for BackupCodesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let saved = self.codes.read(cx).saved();
        let this = cx.weak_entity();
        let close = this.clone();
        let done = this.clone();
        let stay = this.clone();
        let leave = this.clone();
        div()
            .child(
                Dialog::new("backup-codes-dialog")
                    .open(true)
                    .size(DialogSize::Wide)
                    .icon(IconName::ShieldCheck)
                    .eyebrow(m::settings_security_eyebrow())
                    .title(m::settings_security_backup_new_title())
                    .theme(theme)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .child(div().child(Text::new(
                                "lede".into(),
                                m::settings_security_backup_new_lede().into(),
                            )))
                            .child(self.codes.clone()),
                    )
                    .footer(
                        Button::new("backup-codes-done")
                            .primary()
                            .label(m::settings_security_backup_saved_them())
                            .trailing(IconName::Check)
                            .disabled(!saved)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = done.update(cx, |_, cx| cx.emit(CeremonyEvent::Closed));
                            }),
                    )
                    .on_close(move |_, cx| {
                        let _ = close.update(cx, |this, cx| this.request_close(cx));
                    }),
            )
            .when(self.leaving, |el| {
                el.child(leave_confirm(
                    "backup-codes-leave",
                    m::settings_secret_leave_backup_codes(),
                    theme,
                    move |_, cx| {
                        let _ = stay.update(cx, |this, cx| {
                            this.leaving = false;
                            cx.notify();
                        });
                    },
                    move |_, cx| {
                        let _ = leave.update(cx, |_, cx| cx.emit(CeremonyEvent::Closed));
                    },
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_file_matches_the_web_layout() {
        let codes = vec!["AAAA-BBBB".to_owned(); 10];
        let date = jiff::civil::date(2026, 12, 4);
        let body = file(&codes, "ora@temail.org", date);
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines[3], "Account:   ora@temail.org");
        assert_eq!(lines[4], "Generated: 2026-12-04");
        assert_eq!(lines[8], "   1. AAAA-BBBB");
        assert_eq!(lines[17], "  10. AAAA-BBBB");
        assert!(body.ends_with("can sign in.\n"));
    }
}
