use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, EventEmitter, IntoElement,
    ParentElement, PathPromptOptions, Render, SharedString, Styled, Subscription, Text, Window,
    div,
};
use thelemail_core::contact_keys::{self, ImportError, Imported, MAX_KEY_BYTES, Review};
use thelemail_core::trust::format::fingerprint_hex;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, TextArea, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use crate::services::Services;
use crate::settings::ceremony::{CeremonyEvent, error_line, pane, shell};
use crate::settings::task;

pub fn card(theme: Theme, open: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    SettingsCard::new("contact-keys-card")
        .title(m::settings_security_contact_keys_title())
        .theme(theme)
        .child(
            SettingsRow::new("contact-keys-row")
                .title(m::settings_security_contact_keys_row())
                .description(m::settings_security_contact_keys_desc())
                .control(
                    Button::new("contact-keys-import")
                        .tonal()
                        .size(Size::Sm)
                        .icon(IconName::Upload)
                        .label(m::settings_security_contact_keys_import())
                        .theme(theme)
                        .on_click(move |_, window, cx| open(window, cx)),
                )
                .theme(theme),
        )
}

pub fn import_message(err: ImportError) -> Option<&'static str> {
    match err {
        ImportError::Cancelled => None,
        ImportError::Rejected => Some(m::settings_import_key_rejected()),
        ImportError::Failed => Some(m::settings_import_key_failed()),
    }
}

pub struct ImportKey {
    account_id: String,
    address: Entity<InputState>,
    armored: Entity<TextareaState>,
    busy: bool,
    error: Option<&'static str>,
    review: Option<Review>,
    imported: Option<Imported>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for ImportKey {}

impl ImportKey {
    pub fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("name@example.org"));
        let armored = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        });
        let subscriptions = vec![
            cx.subscribe_in(
                &address,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.inspect(window, cx),
                    _ => {}
                },
            ),
            cx.subscribe(&armored, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        address.update(cx, |s, cx| s.focus(window, cx));
        Self {
            account_id,
            address,
            armored,
            busy: false,
            error: None,
            review: None,
            imported: None,
            _subscriptions: subscriptions,
        }
    }

    fn target(&self, cx: &App) -> String {
        contact_keys::target(&self.address.read(cx).value())
    }

    fn can_review(&self, cx: &App) -> bool {
        !self.busy
            && contact_keys::can_review(
                &self.address.read(cx).value(),
                &self.armored.read(cx).value(),
            )
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(m::settings_import_key_choose_file().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn(async move {
                    let size = std::fs::metadata(&path).map(|m| m.len())?;
                    if size > MAX_KEY_BYTES {
                        return Ok(None);
                    }
                    std::fs::read_to_string(&path).map(Some)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(Some(text)) => {
                        this.armored
                            .update(cx, |s, cx| s.set_value(text, window, cx));
                        this.error = None;
                    }
                    Ok(None) => this.error = Some(m::settings_import_key_too_large()),
                    Err(err) => {
                        tracing::warn!("contact keys: reading the key file failed: {err}");
                        this.error = Some(m::settings_import_key_malformed());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn inspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_review(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let armored = self.armored.read(cx).value().to_string();
        task::run_in(
            window,
            cx,
            async move { contact_keys::inspect(&armored) },
            |this, review, _, cx| {
                this.busy = false;
                match review {
                    Some(review) => this.review = Some(review),
                    None => this.error = Some(m::settings_import_key_malformed()),
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.review.is_none() || self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let address = self.target(cx);
        let armored = self.armored.read(cx).value().to_string();
        task::run_in(
            window,
            cx,
            async move { contact_keys::import(&core, &account_id, &address, &armored).await },
            |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(imported) => this.imported = Some(imported),
                    Err(err) => {
                        if err != ImportError::Cancelled {
                            tracing::warn!("contact keys: import failed: {err}");
                        }
                        this.error = import_message(err);
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.review = None;
        self.error = None;
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(CeremonyEvent::Closed);
        }
    }
}

fn mono_block(text: String, theme: Theme) -> impl IntoElement {
    div()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(theme.color(ColorToken::BgSunken))
        .border_1()
        .border_color(theme.color(ColorToken::Border))
        .font_family(FONT_MONO.name)
        .text_size(px(12.0 * FONT_MONO.size_adjust))
        .text_color(theme.color(ColorToken::Fg))
        .child(Text::new("fingerprint".into(), text.into()))
}

fn field(label: &'static str, body: impl IntoElement, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(FieldLabel::new(label).theme(theme))
        .child(body)
}

impl ImportKey {
    fn body(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        if let Some(imported) = &self.imported {
            return pane()
                .child(div().child(Text::new(
                    "done".into(),
                    m::settings_import_key_done(imported.address.clone()).into(),
                )))
                .child(field(
                    m::settings_forwarding_fingerprint(),
                    mono_block(fingerprint_hex(&imported.fingerprint_hex), theme),
                    theme,
                ))
                .child(
                    Status::new("ik-pinned")
                        .tone(Tone::Ok)
                        .text(m::settings_import_key_pinned())
                        .theme(theme),
                )
                .into_any_element();
        }
        if let Some(review) = &self.review {
            let target = self.target(cx);
            let mismatch = !contact_keys::user_ids_match(&review.user_ids, &target);
            let uids: AnyElement = if review.user_ids.is_empty() {
                div()
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new(
                        "no-user-ids".into(),
                        m::settings_import_key_no_user_ids().into(),
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .font_family(FONT_MONO.name)
                    .text_size(px(12.0 * FONT_MONO.size_adjust))
                    .children(review.user_ids.iter().enumerate().map(|(i, uid)| {
                        Text::new(
                            ElementId::Name(format!("user-id-{i}").into()),
                            SharedString::from(uid.clone()),
                        )
                    }))
                    .into_any_element()
            };
            return pane()
                .child(div().child(Text::new(
                    "review-lede".into(),
                    m::settings_import_key_review_lede(target.clone()).into(),
                )))
                .child(field(
                    m::settings_forwarding_fingerprint(),
                    mono_block(fingerprint_hex(&review.fingerprint_hex), theme),
                    theme,
                ))
                .child(field(m::settings_import_key_user_ids(), uids, theme))
                .when(mismatch, |el| {
                    el.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(RADIUS_CONTROL))
                            .bg(theme.color(ColorToken::Warning100))
                            .text_color(theme.color(ColorToken::Warning700))
                            .child(
                                div().pt(px(2.0)).child(
                                    Icon::hidden(IconName::Warning)
                                        .size(15.0)
                                        .color(theme.color(ColorToken::Warning700)),
                                ),
                            )
                            .child(div().flex_1().min_w_0().child(Text::new(
                                "uid-mismatch".into(),
                                m::settings_import_key_uid_mismatch(target).into(),
                            ))),
                    )
                })
                .children(self.error.map(|text| error_line("ik-error", text, theme)))
                .into_any_element();
        }
        let this = cx.weak_entity();
        pane()
            .child(div().child(Text::new(
                "lede".into(),
                m::settings_import_key_lede().into(),
            )))
            .child(
                TextField::new("ik-address", &self.address)
                    .label(m::settings_import_key_address())
                    .disabled(self.busy)
                    .theme(theme),
            )
            .child(
                div().h(px(180.0)).child(
                    TextArea::new("ik-armored", &self.armored)
                        .label(m::settings_import_key_armored())
                        .disabled(self.busy)
                        .theme(theme),
                ),
            )
            .child(
                div().child(
                    Button::new("ik-file")
                        .ghost()
                        .icon(IconName::FileUpload)
                        .label(m::settings_import_key_choose_file())
                        .disabled(self.busy)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.pick_file(window, cx));
                        }),
                ),
            )
            .children(self.error.map(|text| error_line("ik-error", text, theme)))
            .into_any_element()
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let neutral = |id: &'static str, label: &'static str| {
            Button::new(id)
                .variant(Variant::Neutral)
                .label(label)
                .disabled(self.busy)
                .theme(theme)
        };
        if self.imported.is_some() {
            let done = this.clone();
            return vec![
                Button::new("ik-done")
                    .primary()
                    .label(m::common_done())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = done.update(cx, |_, cx| cx.emit(CeremonyEvent::Completed));
                    })
                    .into_any_element(),
            ];
        }
        if self.review.is_some() {
            let back = this.clone();
            let pin = this.clone();
            return vec![
                neutral("ik-back", m::common_back())
                    .on_click(move |_, _, cx| {
                        let _ = back.update(cx, |this, cx| this.back(cx));
                    })
                    .into_any_element(),
                Button::new("ik-pin")
                    .primary()
                    .label(if self.busy {
                        m::settings_import_key_pinning()
                    } else {
                        m::settings_import_key_pin()
                    })
                    .disabled(self.busy)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = pin.update(cx, |this, cx| this.pin(window, cx));
                    })
                    .into_any_element(),
            ];
        }
        let cancel = this.clone();
        let review = this.clone();
        vec![
            neutral("ik-cancel", m::common_cancel())
                .on_click(move |_, _, cx| {
                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element(),
            Button::new("ik-review")
                .primary()
                .label(m::settings_import_key_review())
                .disabled(!self.can_review(cx))
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = review.update(cx, |this, cx| this.inspect(window, cx));
                })
                .into_any_element(),
        ]
    }
}

impl Render for ImportKey {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let body = self.body(theme, cx);
        let footer = self.footer(theme, cx);
        let close = cx.weak_entity();
        let mut dialog = shell(
            "import-key",
            IconName::Upload,
            m::settings_security_contact_keys_title(),
            m::settings_import_key_title(),
            None,
            theme,
        )
        .child(body)
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        for item in footer {
            dialog = dialog.footer(item);
        }
        dialog
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declined_reauth_is_silent() {
        assert_eq!(import_message(ImportError::Cancelled), None);
        assert_eq!(
            import_message(ImportError::Rejected),
            Some(m::settings_import_key_rejected())
        );
    }
}
