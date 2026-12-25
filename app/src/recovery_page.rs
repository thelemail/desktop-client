use std::time::Instant;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Task, Text, Window, div, relative,
};
use thelemail_core::recovery::kit::{self, KitInput, KitText};
use thelemail_core::recovery::{self, Setup, SetupError};
use thelemail_i18n::dates::format_date_spelled;
use thelemail_i18n::{DateFormat, DateStyle, TimeFormat, m};
use thelemail_ui::auth::{AuthCard, AuthOption, PhraseWord, phrase_grid};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::Checkbox;
use thelemail_ui::feedback::{Fine, Status, Tone};
use thelemail_ui::icons::IconName;
use thelemail_ui::state::{Delayed, Latest};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};
use zeroize::Zeroizing;

use crate::account_head::blocked_message;
use crate::nav::navigator;
use crate::router::{Route, resolve_return_to};
use crate::secure::{self, CaptureGuard};
use crate::services::Services;

const PANEL_PAD: f32 = 12.0;
const PANEL_RADIUS: f32 = 16.0;
const META_FONT: f32 = 11.5;
const COVER_ALPHA: f32 = 0.55;
const COVER_PAD: f32 = 24.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Pdf,
    Copy,
    Print,
}

#[derive(Debug, Default, Clone, Copy)]
struct Saved {
    pdf: bool,
    copy: bool,
    print: bool,
}

impl Saved {
    fn any(self) -> bool {
        self.pdf || self.copy || self.print
    }

    fn get(self, way: Way) -> bool {
        match way {
            Way::Pdf => self.pdf,
            Way::Copy => self.copy,
            Way::Print => self.print,
        }
    }

    fn set(&mut self, way: Way) {
        match way {
            Way::Pdf => self.pdf = true,
            Way::Copy => self.copy = true,
            Way::Print => self.print = true,
        }
    }
}

pub fn setup_message(err: SetupError) -> SharedString {
    match err {
        SetupError::Head(blocked) => blocked_message(blocked).into(),
        SetupError::ConfirmNeeded => m::recovery_start_confirm_needed().into(),
        SetupError::Locked => m::settings_ceremony_recovery_err_locked().into(),
        SetupError::Failed => m::settings_ceremony_recovery_err_generate().into(),
    }
}

pub struct RecoveryPage {
    slot: u8,
    account_id: Option<String>,
    email: String,
    return_to: Route,
    setup: Option<Setup>,
    generating: bool,
    generate_error: Option<SharedString>,
    indicator: Delayed,
    revealed: bool,
    ack: bool,
    saved: Saved,
    save_error: Option<SharedString>,
    submitting: bool,
    submit_error: Option<SharedString>,
    capture: Option<CaptureGuard>,
    attempt: Latest,
    _tick: Option<Task<()>>,
}

impl RecoveryPage {
    pub fn new(
        slot: u8,
        redirect: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let record = cx.global::<Services>().core().accounts().by_slot(slot);
        let mut page = Self {
            slot,
            account_id: record.as_ref().map(|r| r.account_id.clone()),
            email: record.map(|r| r.email).unwrap_or_default(),
            return_to: resolve_return_to(redirect.as_deref(), slot),
            setup: None,
            generating: false,
            generate_error: None,
            indicator: Delayed::new(),
            revealed: false,
            ack: false,
            saved: Saved::default(),
            save_error: None,
            submitting: false,
            submit_error: None,
            capture: None,
            attempt: Latest::new(),
            _tick: None,
        };
        page.generate(window, cx);
        page
    }

    pub fn is_for(&self, slot: u8, redirect: &Option<String>) -> bool {
        self.slot == slot && self.return_to == resolve_return_to(redirect.as_deref(), slot)
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.setup.is_none() && self.generate_error.is_none();
        let Some(at) = self.indicator.update(active, (), Instant::now()) else {
            self._tick = None;
            return;
        };
        let wait = at.saturating_duration_since(Instant::now());
        self._tick = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.tick(window, cx);
                cx.notify();
            });
        }));
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.generating {
            return;
        }
        let Some(account_id) = self.account_id.clone() else {
            self.generate_error = Some(m::settings_ceremony_recovery_err_generate().into());
            return;
        };
        let core = cx.global::<Services>().core().clone();
        let unlocked = core
            .keystore()
            .status()
            .accounts
            .iter()
            .any(|a| a.account_id == account_id && a.unlocked);
        if !unlocked {
            self.tick(window, cx);
            return;
        }
        self.generating = true;
        self.generate_error = None;
        self.tick(window, cx);
        cx.notify();
        let token = self.attempt.begin();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = recovery::setup_start(&core, &account_id).await;
            let _ = done_tx.send(result).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = done_rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                this.generating = false;
                match result {
                    Ok(setup) => this.setup = Some(setup),
                    Err(err) => {
                        tracing::warn!("recovery: generating the phrase failed: {err}");
                        this.generate_error = Some(setup_message(err));
                    }
                }
                this.tick(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.is_none() || self.revealed {
            return;
        }
        self.capture = Some(CaptureGuard::new(window));
        self.revealed = true;
        cx.notify();
    }

    fn kit(&self) -> Option<Zeroizing<Vec<u8>>> {
        self.setup
            .as_ref()
            .map(|setup| kit_bytes(setup, &self.email))
    }

    fn run(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        if !self.revealed {
            return;
        }
        self.save_error = None;
        match way {
            Way::Copy => {
                let Some(setup) = &self.setup else {
                    return;
                };
                if secure::copy_secret(&setup.phrase(), cx) {
                    self.saved.set(Way::Copy);
                } else {
                    self.save_error = Some(m::recovery_start_copy_failed().into());
                }
            }
            Way::Print => match self.kit() {
                Some(bytes) if secure::print_pdf(window, &bytes) => self.saved.set(Way::Print),
                _ => self.save_error = Some(m::recovery_start_save_failed().into()),
            },
            Way::Pdf => self.save_pdf(window, cx),
        }
        cx.notify();
    }

    fn save_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let directory = secure::default_directory();
        let chosen = cx.prompt_for_new_path(&directory, Some(kit::FILENAME));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.save_error = Some(m::recovery_start_save_failed().into());
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(Some(bytes)) = this.update(cx, |this, _| this.kit()) else {
                return;
            };
            let written = cx
                .background_executor()
                .spawn(async move { secure::write_private(&path, &bytes) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match written {
                    Ok(()) => this.saved.set(Way::Pdf),
                    Err(err) => {
                        tracing::warn!("recovery: saving the kit failed: {err}");
                        this.save_error = Some(m::recovery_start_save_failed().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn can_finish(&self) -> bool {
        self.setup.is_some() && self.revealed && self.ack && self.saved.any() && !self.submitting
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_finish() {
            return;
        }
        let Some(setup) = self.setup.take() else {
            return;
        };
        self.submitting = true;
        self.submit_error = None;
        cx.notify();
        let token = self.attempt.begin();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        runtime.spawn(async move {
            let result = recovery::setup_commit(&core, &setup).await;
            let _ = done_tx.send((setup, result)).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok((setup, result)) = done_rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !this.attempt.is_current(token) {
                    return;
                }
                match result {
                    Ok(()) => this.committed(setup, cx),
                    Err(err) => {
                        tracing::warn!("recovery: saving the phrase failed: {err}");
                        this.setup = Some(setup);
                        this.submitting = false;
                        this.submit_error = Some(match err {
                            SetupError::ConfirmNeeded => m::recovery_start_confirm_needed().into(),
                            _ => m::settings_ceremony_recovery_err_save().into(),
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn committed(&mut self, setup: Setup, cx: &mut Context<Self>) {
        drop(setup);
        self.capture = None;
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        if let Some(account_id) = self.account_id.clone() {
            runtime.spawn(async move {
                thelemail_core::account::load_profile(&core, &account_id).await;
            });
        }
        let route = self.return_to.clone();
        navigator(cx).update(cx, |nav, cx| nav.reset(route, cx));
    }

    fn hint(&self) -> (Tone, SharedString) {
        if let Some(error) = self.submit_error.as_ref().or(self.save_error.as_ref()) {
            return (Tone::Bad, error.clone());
        }
        let text: SharedString = if !self.revealed && self.setup.is_some() {
            m::recovery_start_hint_reveal().into()
        } else if self.revealed && !self.saved.any() {
            m::recovery_start_hint_save().into()
        } else if self.revealed && !self.ack {
            m::recovery_start_hint_ack().into()
        } else {
            SharedString::default()
        };
        (Tone::Hint, text)
    }
}

impl Render for RecoveryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let card = self.card(&theme, cx);
        crate::auth_shell::bare(theme, cx).child(card)
    }
}

impl RecoveryPage {
    fn card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let words: Vec<SharedString> = match &self.setup {
            Some(setup) if self.revealed => setup
                .words()
                .iter()
                .map(|w| SharedString::from(w.to_string()))
                .collect(),
            _ => vec![SharedString::default(); recovery::phrase::WORDS],
        };
        let grid = phrase_grid().children(words.into_iter().enumerate().map(|(i, word)| {
            PhraseWord::new(("recovery-word", i), i + 1, word)
                .shown(self.revealed)
                .theme(theme)
        }));
        let meta = div()
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .mx(px(2.0))
            .mt(px(2.0))
            .mb(px(10.0))
            .font_family(FONT_MONO.name)
            .text_size(px(META_FONT * FONT_MONO.size_adjust))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(Text::new(
                "email".into(),
                SharedString::from(self.email.clone()),
            ))
            .child("·")
            .child(Text::new(
                "meta".into(),
                m::recovery_start_phrase_meta().into(),
            ));
        let cover = (!self.revealed).then(|| self.cover(&theme, cx));
        let panel = div()
            .relative()
            .p(px(PANEL_PAD))
            .rounded(px(PANEL_RADIUS))
            .bg(theme.color(ColorToken::BgRaised))
            .border_1()
            .border_color(theme.color(ColorToken::Border))
            .child(meta)
            .child(grid)
            .children(cover);
        let mut ways = vec![
            (
                Way::Pdf,
                IconName::Download,
                m::recovery_start_way_pdf(),
                m::recovery_start_way_pdf_sub(),
            ),
            (
                Way::Copy,
                IconName::Copy,
                m::recovery_start_way_copy(),
                m::recovery_start_way_copy_sub(),
            ),
        ];
        if secure::CAN_PRINT {
            ways.push((
                Way::Print,
                IconName::Print,
                m::recovery_start_way_print(),
                m::recovery_start_way_print_sub(),
            ));
        }
        let options = ways.into_iter().map(|(way, icon, title, sub)| {
            let this = this.clone();
            AuthOption::action(("recovery-way", way as usize), icon, title, sub)
                .done(self.saved.get(way))
                .disabled(!self.revealed)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.run(way, window, cx)).ok();
                })
        });
        let (tone, text) = self.hint();
        let ack = this.clone();
        let finish = this.clone();
        AuthCard::new("recovery-card", m::recovery_start_title())
            .lede(m::auth_s_recovery_sentence())
            .theme(theme)
            .child(panel)
            .child(Fine::new().theme(theme).child(Text::new(
                "note".into(),
                m::recovery_start_phrase_note().into(),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .font_family(FONT_SANS.name)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(13.0 * FONT_SANS.size_adjust))
                            .line_height(relative(1.3))
                            .text_color(theme.color(ColorToken::Fg))
                            .child(Text::new("keep".into(), m::auth_s_recovery_keep().into())),
                    )
                    .children(options),
            )
            .child(
                Checkbox::new("recovery-ack")
                    .checked(self.ack)
                    .label(m::recovery_start_ack())
                    .disabled(self.submitting)
                    .theme(theme)
                    .on_change(move |_, _, cx| {
                        ack.update(cx, |this, cx| {
                            this.ack = !this.ack;
                            cx.notify();
                        })
                        .ok();
                    }),
            )
            .child(
                Status::new("recovery-status")
                    .tone(tone)
                    .text(text)
                    .theme(theme),
            )
            .child(
                Button::new("recovery-finish")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::recovery_start_open_mailbox())
                    .busy(self.submitting)
                    .busy_label(m::settings_ceremony_recovery_saving())
                    .disabled(!self.can_finish() && !self.submitting)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        finish.update(cx, |this, cx| this.finish(window, cx)).ok();
                    }),
            )
            .child(Fine::new().center().theme(theme).child(Text::new(
                "footer".into(),
                m::recovery_start_footer().into(),
            )))
            .into_any_element()
    }

    fn cover(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let veil = theme.color(ColorToken::BgRaised);
        let body: Option<AnyElement> = if self.setup.is_some() {
            Some(
                Button::new("recovery-reveal")
                    .tonal()
                    .size(Size::Lg)
                    .icon(IconName::Eye)
                    .label(m::settings_ceremony_recovery_reveal())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| this.reveal(window, cx)).ok();
                    })
                    .into_any_element(),
            )
        } else if let Some(error) = &self.generate_error {
            Some(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .w_full()
                    .px(px(COVER_PAD))
                    .child(
                        Status::new("recovery-generate-error")
                            .tone(Tone::Bad)
                            .text(error.clone())
                            .theme(theme),
                    )
                    .child(
                        Button::new("recovery-retry")
                            .size(Size::Lg)
                            .icon(IconName::RotateRight)
                            .label(m::recovery_start_retry())
                            .disabled(self.generating)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| this.generate(window, cx)).ok();
                            }),
                    )
                    .into_any_element(),
            )
        } else if self.indicator.visible() {
            Some(
                Status::new("recovery-generating")
                    .tone(Tone::Busy)
                    .text(m::settings_ceremony_recovery_generating())
                    .theme(theme)
                    .into_any_element(),
            )
        } else {
            None
        };
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(PANEL_RADIUS))
            .bg(veil.alpha(veil.a * COVER_ALPHA))
            .when_some(body, |el, body| el.child(body))
            .into_any_element()
    }
}

pub fn kit_bytes(setup: &Setup, email: &str) -> Zeroizing<Vec<u8>> {
    let style = DateStyle::current(DateFormat::Dmy, TimeFormat::H24);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_default();
    let created = format_date_spelled(now, &style);
    let text = KitText::current();
    kit::build(&KitInput {
        words: setup.words(),
        email,
        created: &created,
        text: &text,
    })
}

pub fn new(
    slot: u8,
    redirect: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<RecoveryPage> {
    cx.new(|cx| RecoveryPage::new(slot, redirect, window, cx))
}
