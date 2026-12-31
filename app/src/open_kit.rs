use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement,
    PathPromptOptions, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::recovery::offline::{self, MIN_PASSPHRASE};
use thelemail_core::recovery::phrase;
use thelemail_i18n::dates::{format_clock, format_date_spelled};
use thelemail_i18n::{DateFormat, DateStyle, TimeFormat, m};
use thelemail_keystore::{RecoveryKitContents, export_recovery_kit, open_recovery_kit};
use thelemail_ui::auth::{AuthStep, Gate, link_row};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::{Link, Note, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, PasswordField};
use thelemail_ui::icons::IconName;
use thelemail_ui::text::TextTokens as _;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;
use zeroize::Zeroizing;

use crate::phrase_input::{PhraseEvent, PhraseInput};
use crate::router::AuthPage;
use crate::secure;
use crate::settings::security::millis;
use crate::settings::task;

struct Picked {
    name: SharedString,
    bytes: Vec<u8>,
}

struct Opened {
    contents: RecoveryKitContents,
    phrase: Zeroizing<String>,
}

pub struct OpenKit {
    picked: Option<Picked>,
    words: Entity<PhraseInput>,
    opened: Option<Opened>,
    busy: bool,
    error: Option<&'static str>,
    bad_words: bool,
    saved: bool,
    passphrase: Entity<PasswordField>,
    repeat: Entity<PasswordField>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(window: &mut Window, cx: &mut App) -> Entity<OpenKit> {
    cx.new(|cx| OpenKit::new(window, cx))
}

fn refusal(code: Option<&str>) -> &'static str {
    match code {
        Some("phrase") => m::offline_kit_open_err_words(),
        Some("decrypt") => m::offline_kit_open_err_match(),
        Some(_) => m::offline_kit_open_err_damaged(),
        None => m::offline_kit_open_err_other(),
    }
}

fn evidence(state: &str) -> &'static str {
    match state {
        "confirmed" => m::offline_kit_evidence_confirmed(),
        "absent" => m::offline_kit_evidence_absent(),
        _ => m::offline_kit_evidence_unconfirmed(),
    }
}

fn captured(iso: &str) -> String {
    let style = DateStyle::current(DateFormat::Dmy, TimeFormat::H24);
    millis(iso)
        .map(|ms| {
            format!(
                "{}, {}",
                format_date_spelled(ms, &style),
                format_clock(ms, &style)
            )
        })
        .unwrap_or_default()
}

impl OpenKit {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let words = cx.new(|cx| PhraseInput::new("kit-word", phrase::WORDS, window, cx));
        let passphrase =
            cx.new(|cx| PasswordField::new("kit-passphrase", window, cx).size(FieldSize::Lg));
        let repeat = cx
            .new(|cx| PasswordField::new("kit-passphrase-repeat", window, cx).size(FieldSize::Lg));
        let mut subscriptions = vec![cx.subscribe_in(
            &words,
            window,
            |this, _, event: &PhraseEvent, window, cx| match event {
                PhraseEvent::Changed => {
                    this.error = None;
                    this.bad_words = false;
                    cx.notify();
                }
                PhraseEvent::Submitted => this.open(window, cx),
            },
        )];
        for field in [&passphrase, &repeat] {
            let state = field.read(cx).state().clone();
            subscriptions.push(cx.subscribe_in(
                &state,
                window,
                |this, _: &Entity<InputState>, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => this.passphrase_edited(cx),
                    InputEvent::PressEnter { .. } => this.export(window, cx),
                    _ => {}
                },
            ));
        }
        Self {
            picked: None,
            words,
            opened: None,
            busy: false,
            error: None,
            bad_words: false,
            saved: false,
            passphrase,
            repeat,
            _subscriptions: subscriptions,
        }
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(m::offline_kit_open_choose().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.picked = None;
                this.error = None;
                cx.notify();
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                task::run_in(
                    window,
                    cx,
                    async move { offline::read_file(&path).await },
                    move |this, result, window, cx| {
                        match result {
                            Ok(bytes) => {
                                this.picked = Some(Picked {
                                    name: name.into(),
                                    bytes,
                                });
                                this.words.update(cx, |w, cx| w.focus(0, window, cx));
                            }
                            Err(err) => {
                                tracing::warn!("offline kit: reading the file failed: {err}");
                                this.error = Some(m::offline_kit_open_err_damaged());
                            }
                        }
                        cx.notify();
                    },
                )
                .detach();
            });
        })
        .detach();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) = &self.picked else {
            return;
        };
        if self.busy || self.opened.is_some() || !self.words.read(cx).filled(cx) {
            return;
        }
        let bytes = picked.bytes.clone();
        let phrase = self.words.read(cx).phrase(cx);
        self.busy = true;
        self.error = None;
        self.bad_words = false;
        cx.notify();
        task::run_in(
            window,
            cx,
            async move {
                let result = open_recovery_kit(bytes, phrase.clone()).await;
                (phrase, result)
            },
            |this, (phrase, result), window, cx| {
                this.busy = false;
                match result {
                    Ok(contents) => {
                        this.words.update(cx, |w, cx| w.clear(window, cx));
                        this.opened = Some(Opened { contents, phrase });
                        let state = this.passphrase.read(cx).state().clone();
                        state.update(cx, |s, cx| s.focus(window, cx));
                    }
                    Err(err) => {
                        tracing::warn!("offline kit: opening failed: {err}");
                        this.bad_words = err.code() == Some("phrase");
                        this.error = Some(refusal(err.code()));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn value(field: &Entity<PasswordField>, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(field.read(cx).state().read(cx).value().to_string())
    }

    fn mismatch(&self, cx: &App) -> bool {
        let repeat = Self::value(&self.repeat, cx);
        !Self::value(&self.passphrase, cx).starts_with(repeat.as_str())
    }

    fn passphrase_edited(&mut self, cx: &mut Context<Self>) {
        let bad = self.mismatch(cx);
        self.repeat.update(cx, |f, cx| f.set_invalid(bad, cx));
        if !Self::value(&self.passphrase, cx).is_empty() {
            self.saved = false;
            self.error = None;
        }
        cx.notify();
    }

    fn can_export(&self, cx: &App) -> bool {
        let passphrase = Self::value(&self.passphrase, cx);
        passphrase.chars().count() >= MIN_PASSPHRASE
            && *passphrase == *Self::value(&self.repeat, cx)
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(picked), Some(opened)) = (&self.picked, &self.opened) else {
            return;
        };
        if self.busy || !self.can_export(cx) {
            return;
        }
        let bytes = picked.bytes.clone();
        let phrase = opened.phrase.clone();
        let name = offline::keys_filename(&opened.contents.kit_id);
        let passphrase = Self::value(&self.passphrase, cx);
        let chosen = cx.prompt_for_new_path(&secure::default_directory(), Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.error = Some(m::offline_kit_export_failed());
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = true;
                this.saved = false;
                this.error = None;
                cx.notify();
                task::run_in(
                    window,
                    cx,
                    async move {
                        let keys = export_recovery_kit(bytes, phrase, passphrase)
                            .await
                            .map_err(|err| err.to_string())?;
                        tokio::task::spawn_blocking(move || {
                            secure::write_private(&path, keys.as_bytes())
                        })
                        .await
                        .map_err(|err| err.to_string())?
                        .map_err(|err| err.to_string())
                    },
                    |this, result, window, cx| {
                        this.busy = false;
                        match result {
                            Ok(()) => {
                                this.saved = true;
                                this.clear_passphrase(window, cx);
                            }
                            Err(err) => {
                                tracing::warn!("offline kit: export failed: {err}");
                                this.error = Some(m::offline_kit_export_failed());
                            }
                        }
                        cx.notify();
                    },
                )
                .detach();
            });
        })
        .detach();
    }

    fn clear_passphrase(&self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.passphrase, &self.repeat] {
            let state = field.read(cx).state().clone();
            state.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_passphrase(window, cx);
        self.words.update(cx, |w, cx| w.clear(window, cx));
        self.opened = None;
        self.picked = None;
        self.error = None;
        self.saved = false;
        cx.notify();
    }

    fn pick_card(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let pick = cx.weak_entity();
        let submit = cx.weak_entity();
        self.words
            .update(cx, |w, cx| w.set_state(self.bad_words, self.busy, cx));
        let (tone, text) = match self.error {
            Some(error) => (Tone::Bad, error),
            None => (Tone::Hint, m::offline_kit_open_words_tip()),
        };
        let (icon, label): (_, SharedString) = match &self.picked {
            Some(picked) => (IconName::Check, picked.name.clone()),
            None => (IconName::Archive, m::offline_kit_open_choose().into()),
        };
        let ready = self.picked.is_some() && self.words.read(cx).filled(cx);
        AuthStep::new("open-kit-card", m::offline_kit_open_title())
            .gate(Gate::Closed)
            .compact()
            .lede(m::offline_kit_open_lede())
            .theme(theme)
            .child(
                Button::new("kit-choose")
                    .variant(if self.picked.is_some() {
                        Variant::Neutral
                    } else {
                        Variant::Tonal
                    })
                    .block()
                    .icon(icon)
                    .label(label)
                    .disabled(self.busy)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = pick.update(cx, |this, cx| this.pick(window, cx));
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::offline_kit_open_words())
                            .theme(theme)
                            .control(self.words.clone()),
                    )
                    .child(
                        Status::new("kit-words-status")
                            .slot()
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(
                Button::new("kit-open")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::offline_kit_open_submit())
                    .busy(self.busy)
                    .busy_label(m::offline_kit_open_busy())
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = submit.update(cx, |this, cx| this.open(window, cx));
                    }),
            )
            .into_any_element()
    }

    fn opened_card(&self, opened: &Opened, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let contents = &opened.contents;
        let submit = cx.weak_entity();
        let again = cx.weak_entity();
        let fact = |id: &'static str, term: &'static str, value: String, code: bool| {
            div()
                .flex()
                .items_start()
                .gap(px(12.0))
                .child(
                    div()
                        .w(px(130.0))
                        .flex_none()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(term),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(code, |el| el.code(12.0))
                        .child(Text::new(id.into(), value.into())),
                )
        };
        let (tone, text) = if self.mismatch(cx) {
            (Tone::Bad, m::offline_kit_export_mismatch())
        } else if let Some(error) = self.error {
            (Tone::Bad, error)
        } else if self.saved {
            (Tone::Ok, m::offline_kit_export_saved())
        } else {
            (Tone::Hint, m::offline_kit_export_hint())
        };
        AuthStep::new("kit-opened-card", m::offline_kit_opened_title())
            .gate(Gate::Open)
            .compact()
            .lede(m::offline_kit_opened_lede(captured(&contents.captured_at)))
            .theme(theme)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .text_size(px(13.0))
                    .child(fact(
                        "kit-account",
                        m::offline_kit_opened_account(),
                        contents.account_id.clone(),
                        true,
                    ))
                    .child(fact(
                        "kit-version",
                        m::offline_kit_opened_file(),
                        contents.snapshot_revision.to_string(),
                        false,
                    ))
                    .child(fact(
                        "kit-keys",
                        m::offline_kit_opened_keys(),
                        contents.private_keys().to_string(),
                        false,
                    ))
                    .child(fact(
                        "kit-log",
                        m::offline_kit_opened_log(),
                        evidence(&contents.evidence).to_owned(),
                        false,
                    )),
            )
            .child(Note::new("kit-apart").theme(theme).child(Text::new(
                "text".into(),
                m::offline_kit_point_apart().into(),
            )))
            .child(
                FieldLabel::new(m::offline_kit_export_label())
                    .theme(theme)
                    .control(self.passphrase.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::offline_kit_export_confirm())
                            .theme(theme)
                            .control(self.repeat.clone()),
                    )
                    .child(
                        Status::new("kit-export-status")
                            .slot()
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .child(
                Button::new("kit-export")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::offline_kit_export_submit())
                    .busy(self.busy)
                    .busy_label(m::offline_kit_export_busy())
                    .disabled(!self.busy && !self.can_export(cx))
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = submit.update(cx, |this, cx| this.export(window, cx));
                    }),
            )
            .child(
                link_row(&theme).child(
                    Link::new("kit-again", m::offline_kit_open_another())
                        .muted()
                        .disabled(self.busy)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = again.update(cx, |this, cx| this.restart(window, cx));
                        }),
                ),
            )
            .into_any_element()
    }
}

impl Render for OpenKit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.passphrase.update(cx, |p, cx| {
            p.set_label(m::offline_kit_export_label(), cx);
            p.set_disabled(self.busy, cx);
        });
        self.repeat.update(cx, |p, cx| {
            p.set_label(m::offline_kit_export_confirm(), cx);
            p.set_disabled(self.busy, cx);
        });
        let card = match &self.opened {
            Some(opened) => self.opened_card(opened, theme, cx),
            None => self.pick_card(theme, cx),
        };
        crate::auth_shell::shell(&AuthPage::OpenKit, theme, cx).child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_refusal_names_what_to_fix() {
        assert_eq!(refusal(Some("phrase")), m::offline_kit_open_err_words());
        assert_eq!(refusal(Some("decrypt")), m::offline_kit_open_err_match());
        for code in ["malformed", "signature", "history", "too-large", "context"] {
            assert_eq!(refusal(Some(code)), m::offline_kit_open_err_damaged());
        }
        assert_eq!(refusal(None), m::offline_kit_open_err_other());
    }
}
