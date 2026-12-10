use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Text, Window, div,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::twofactor::{self, Credential, CredentialKind, Status};
use thelemail_core::security;
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::{ConfirmDialog, ConfirmTone};
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsNote, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::codes::BackupCodesDialog;
use super::{Ctx, Launch, Method, SecurityEvent, date_style, declined, fmt_date, keys_supported};
use crate::settings::ceremony::Kind;
use crate::settings::task;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    DisableTotp,
    DeleteKey { id: String, name: String },
    RenameKey { id: String, name: String },
    RegenCodes,
}

enum Phase {
    Loading,
    Loaded(Status),
    Failed,
}

pub struct SignIn {
    ctx: Ctx,
    phase: Phase,
    action: Option<Action>,
    busy: bool,
    error: Option<&'static str>,
    rename: Entity<InputState>,
    _load: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SecurityEvent> for SignIn {}

pub fn rename_ready(original: &str, value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed != original
        && trimmed.chars().count() <= crate::webauthn::KEY_NAME_MAX_LENGTH
}

impl SignIn {
    pub fn new(ctx: Ctx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rename = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(
            &rename,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        let mut this = Self {
            ctx,
            phase: Phase::Loading,
            action: None,
            busy: false,
            error: None,
            rename,
            _load: None,
            _subscriptions: vec![subscription],
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<crate::services::Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        if matches!(self.phase, Phase::Failed) {
            self.phase = Phase::Loading;
            cx.notify();
        }
        self._load = Some(task::run(
            cx,
            async move { twofactor::status(core.api(), &account_id).await },
            |this, result, cx| {
                match result {
                    Ok(status) => this.phase = Phase::Loaded(status),
                    Err(err) => {
                        tracing::warn!("twofa: loading the sign-in methods failed: {err}");
                        if !matches!(this.phase, Phase::Loaded(_)) {
                            this.phase = Phase::Failed;
                        }
                    }
                }
                cx.notify();
            },
        ));
    }

    fn status(&self) -> Option<&Status> {
        match &self.phase {
            Phase::Loaded(status) => Some(status),
            _ => None,
        }
    }

    fn open(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        if let Action::RenameKey { name, .. } = &action {
            let name = name.clone();
            self.rename.update(cx, |state, cx| {
                state.set_value(name, window, cx);
                state.focus(window, cx);
                state.select_all(window, cx);
            });
        }
        self.action = Some(action);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.action = None;
        cx.notify();
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        match &self.action {
            Some(Action::RenameKey { name, .. }) => {
                rename_ready(name, &self.rename.read(cx).value())
            }
            Some(_) => true,
            None => false,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.ready(cx) {
            return;
        }
        let Some(action) = self.action.clone() else {
            return;
        };
        let core = cx.global::<crate::services::Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let name = self.rename.read(cx).value().trim().to_owned();
        self.busy = true;
        self.error = None;
        cx.notify();
        let work = async move {
            let api = core.api();
            match action {
                Action::DisableTotp => twofactor::totp_disable(api, &account_id)
                    .await
                    .map(|r| (security::adopt(&core, &account_id, &r.session), None)),
                Action::DeleteKey { id, .. } => twofactor::delete_credential(api, &account_id, &id)
                    .await
                    .map(|r| (security::adopt(&core, &account_id, &r.session), None)),
                Action::RenameKey { id, .. } => {
                    twofactor::rename_credential(api, &account_id, &id, &name)
                        .await
                        .map(|()| (true, None))
                }
                Action::RegenCodes => twofactor::regenerate_backup_codes(api, &account_id)
                    .await
                    .map(|r| {
                        (
                            security::adopt(&core, &account_id, &r.session),
                            r.backup_codes.clone(),
                        )
                    }),
            }
        };
        task::run_in(window, cx, work, |this, result, window, cx| {
            this.busy = false;
            this.done(result, window, cx);
        })
        .detach();
    }

    fn done(
        &mut self,
        result: Result<(bool, Option<Vec<String>>), ApiError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok((_, codes)) => {
                self.action = None;
                if let Some(codes) = codes.filter(|c| !c.is_empty()) {
                    let email = self.ctx.email.clone();
                    let view = cx.new(|cx| BackupCodesDialog::new(codes, email, window, cx));
                    self.ctx
                        .host
                        .update(cx, |host, cx| host.launch(Kind::BackupCodes, view, cx));
                }
                self.load(cx);
                cx.emit(SecurityEvent::Touched);
            }
            Err(err) if declined(&err) => {}
            Err(err) => {
                tracing::warn!("twofa: factor change failed: {err}");
                self.error = Some(match err.status() {
                    Some(503) => m::settings_ceremony_twofa_err_unavailable(),
                    _ => m::common_something_went_wrong(),
                });
            }
        }
        cx.notify();
    }

    fn launch(&self, launch: Launch, window: &mut Window, cx: &mut Context<Self>) {
        self.ctx.launch(launch, window, cx);
    }

    fn badge(&self, theme: Theme) -> Badge {
        let (label, tone) = match &self.phase {
            Phase::Loaded(status) if status.enabled => {
                (m::settings_security_2fa_on(), BadgeTone::Success)
            }
            Phase::Loaded(_) => (m::settings_security_2fa_off(), BadgeTone::Warning),
            Phase::Failed => (m::settings_security_2fa_unknown(), BadgeTone::Neutral),
            Phase::Loading => (m::settings_security_2fa_checking(), BadgeTone::Neutral),
        };
        Badge::new("signin-badge", label).tone(tone).theme(theme)
    }

    fn key_meta(&self, credential: &Credential, cx: &Context<Self>) -> String {
        let style = date_style(&self.ctx.account_id, cx);
        let mut parts = vec![m::settings_security_key_added(fmt_date(
            Some(&credential.created_at),
            &style,
        ))];
        if let Some(used) = credential.last_used_at.as_deref() {
            parts.push(m::settings_security_key_last_used(fmt_date(
                Some(used),
                &style,
            )));
        }
        if credential.backup_state == Some(true) {
            parts.push(m::settings_security_key_synced().to_owned());
        }
        parts.join(" · ")
    }

    fn factor_rows(
        &self,
        status: &Status,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let this = cx.weak_entity();
        let mut rows = Vec::new();
        for credential in &status.webauthn_credentials {
            let icon = match credential.kind {
                CredentialKind::Platform => IconName::Fingerprint,
                _ => IconName::UsbDrive,
            };
            let rename = this.clone();
            let remove = this.clone();
            let id = credential.id.clone();
            let name = credential.name.clone();
            let (rename_id, rename_name) = (id.clone(), name.clone());
            rows.push(
                SettingsRow::new(SharedString::from(format!("signin-key-{id}")))
                    .icon(icon)
                    .title_content(title_with_badge(&credential.name, theme))
                    .description(self.key_meta(credential, cx))
                    .when(credential.user_verified == Some(false), |row| {
                        row.child(warn_line(m::settings_security_key_no_pin(), theme))
                    })
                    .control(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child(
                                ghost(
                                    format!("signin-key-rename-{id}"),
                                    m::settings_security_key_rename(),
                                    theme,
                                )
                                .on_click(move |_, window, cx| {
                                    let action = Action::RenameKey {
                                        id: rename_id.clone(),
                                        name: rename_name.clone(),
                                    };
                                    let _ =
                                        rename.update(cx, |this, cx| this.open(action, window, cx));
                                }),
                            )
                            .child(
                                ghost(format!("signin-key-remove-{id}"), m::common_remove(), theme)
                                    .on_click(move |_, window, cx| {
                                        let action = Action::DeleteKey {
                                            id: id.clone(),
                                            name: name.clone(),
                                        };
                                        let _ = remove
                                            .update(cx, |this, cx| this.open(action, window, cx));
                                    }),
                            ),
                    )
                    .theme(theme)
                    .into_any_element(),
            );
        }
        if keys_supported() {
            for (method, icon, title, desc) in [
                (
                    Method::Device,
                    IconName::Fingerprint,
                    m::settings_security_this_device(),
                    m::settings_security_this_device_desc(),
                ),
                (
                    Method::Key,
                    IconName::UsbDrive,
                    m::settings_security_key(),
                    m::settings_security_key_desc(),
                ),
            ] {
                rows.push(self.setup_row(method, icon, title, desc, theme, cx));
            }
        }
        if status.totp_active() {
            let remove = this.clone();
            let style = date_style(&self.ctx.account_id, cx);
            rows.push(
                SettingsRow::new("signin-totp")
                    .icon(IconName::Mobile)
                    .title_content(title_with_badge(m::settings_security_totp(), theme))
                    .description(m::settings_security_totp_meta(fmt_date(
                        status.totp.as_ref().and_then(|t| t.created_at.as_deref()),
                        &style,
                    )))
                    .control(
                        ghost("signin-totp-remove", m::common_remove(), theme).on_click(
                            move |_, window, cx| {
                                let _ = remove.update(cx, |this, cx| {
                                    this.open(Action::DisableTotp, window, cx)
                                });
                            },
                        ),
                    )
                    .theme(theme)
                    .into_any_element(),
            );
        } else {
            rows.push(self.setup_row(
                Method::Totp,
                IconName::Mobile,
                m::settings_security_totp(),
                m::settings_security_totp_desc(),
                theme,
                cx,
            ));
        }
        if status.enabled {
            let regen = this.clone();
            let remaining = status.backup_codes.as_ref().map_or(0, |b| b.remaining);
            rows.push(
                SettingsRow::new("signin-backup")
                    .icon(IconName::LifeRing)
                    .title(m::settings_security_backup_codes())
                    .description(m::settings_security_backup_codes_meta(remaining))
                    .control(
                        ghost(
                            "signin-backup-regen",
                            m::settings_security_backup_regen(),
                            theme,
                        )
                        .icon(IconName::ArrowsRotate)
                        .on_click(move |_, window, cx| {
                            let _ = regen
                                .update(cx, |this, cx| this.open(Action::RegenCodes, window, cx));
                        }),
                    )
                    .theme(theme)
                    .into_any_element(),
            );
            if status.backup_codes.as_ref().is_some_and(|b| b.outdated) {
                rows.push(
                    SettingsNote::new("signin-backup-outdated", IconName::TriangleExclamation)
                        .warn()
                        .theme(theme)
                        .child(Text::new(
                            "text".into(),
                            m::settings_security_backup_outdated().into(),
                        ))
                        .into_any_element(),
                );
            }
        } else {
            let turn_on = this.clone();
            rows.push(
                SettingsNote::new("signin-off", IconName::TriangleExclamation)
                    .warn()
                    .theme(theme)
                    .child(
                        Spans::new(&m::settings_security_2fa_off_note()).interactive(
                            "signin-off-link",
                            &theme,
                            move |_, window, cx| {
                                let _ = turn_on.update(cx, |this, cx| {
                                    this.launch(Launch::TwoFactor(None), window, cx)
                                });
                            },
                        ),
                    )
                    .into_any_element(),
            );
        }
        rows
    }

    fn setup_row(
        &self,
        method: Method,
        icon: IconName,
        title: &'static str,
        desc: &'static str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let this = cx.weak_entity();
        SettingsRow::new(SharedString::from(format!("signin-setup-{method:?}")))
            .icon(icon)
            .title(title)
            .description(desc)
            .control(
                Button::new(SharedString::from(format!("signin-setup-{method:?}-go")))
                    .tonal()
                    .size(Size::Sm)
                    .icon(IconName::Plus)
                    .label(m::settings_security_setup())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.launch(Launch::TwoFactor(Some(method)), window, cx)
                        });
                    }),
            )
            .theme(theme)
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let action = self.action.as_ref()?;
        let count = self.status().map_or(0, Status::factor_count);
        let last = count <= 1;
        let (title, desc, label, danger, icon): (String, &str, &str, bool, IconName) = match action
        {
            Action::DisableTotp => (
                m::settings_security_totp_remove_title().to_owned(),
                if last {
                    m::settings_security_last_factor_warning()
                } else {
                    m::settings_security_totp_remove_desc()
                },
                m::settings_security_totp_remove_confirm(),
                true,
                IconName::ShieldSlash,
            ),
            Action::DeleteKey { name, .. } => (
                m::settings_security_key_remove_title(name),
                if last {
                    m::settings_security_last_factor_warning()
                } else {
                    m::settings_security_key_remove_desc()
                },
                m::settings_security_key_remove_confirm(),
                true,
                IconName::ShieldSlash,
            ),
            Action::RenameKey { name, .. } => (
                m::settings_security_key_rename_title(name),
                m::settings_security_key_rename_desc(),
                m::common_save(),
                false,
                IconName::Pencil,
            ),
            Action::RegenCodes => (
                m::settings_security_backup_regen_title().to_owned(),
                m::settings_security_backup_regen_desc(),
                m::settings_security_backup_regen(),
                false,
                IconName::ArrowsRotate,
            ),
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(div().child(Text::new(
                "signin-factor-desc".into(),
                SharedString::from(desc.to_owned()),
            )));
        if matches!(action, Action::RenameKey { .. }) {
            body = body.child(
                TextField::new("signin-rename", &self.rename)
                    .label(m::settings_ceremony_twofa_key_name_label())
                    .disabled(self.busy)
                    .theme(theme),
            );
        }
        let this = cx.weak_entity();
        let confirm = this.clone();
        Some(
            ConfirmDialog::new("signin-factor", title, label)
                .open(true)
                .tone(if danger {
                    ConfirmTone::Danger
                } else {
                    ConfirmTone::Neutral
                })
                .icon(icon)
                .busy(self.busy)
                .disabled(!self.ready(cx))
                .error(self.error)
                .theme(theme)
                .child(body)
                .on_confirm(move |window, cx| {
                    let _ = confirm.update(cx, |this, cx| this.confirm(window, cx));
                })
                .on_close(move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.close(cx));
                })
                .into_any_element(),
        )
    }
}

fn ghost(id: impl Into<SharedString>, label: &'static str, theme: Theme) -> Button {
    Button::new(id.into())
        .variant(Variant::Ghost)
        .size(Size::Sm)
        .label(label)
        .theme(theme)
}

fn title_with_badge(title: &str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(Text::new(
            "title".into(),
            SharedString::from(title.to_owned()),
        ))
        .child(
            Badge::new(
                SharedString::from(format!("on-{title}")),
                m::settings_security_on(),
            )
            .tone(BadgeTone::Success)
            .theme(theme),
        )
}

fn warn_line(text: &'static str, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0 * FONT_SANS.size_adjust))
        .text_color(theme.color(ColorToken::Warning700))
        .child(
            Icon::hidden(IconName::TriangleExclamation)
                .size(12.0)
                .color(theme.color(ColorToken::Warning700)),
        )
        .child(Text::new("warn".into(), text.into()))
}

impl Render for SignIn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.weak_entity();
        let password = this.clone();
        let mut card = SettingsCard::new("signin-card")
            .title(m::settings_security_signin_title())
            .badge(self.badge(theme))
            .theme(theme)
            .child(
                SettingsRow::new("signin-password")
                    .icon(IconName::Lock)
                    .title(m::settings_security_password_title())
                    .description(m::settings_security_password_desc())
                    .control(
                        Button::new("signin-password-go")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_security_password_cta())
                            .trailing(IconName::ArrowRight)
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = password.update(cx, |this, cx| {
                                    this.launch(Launch::Password, window, cx)
                                });
                            }),
                    )
                    .theme(theme),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .px(px(18.0))
                    .py(px(10.0))
                    .bg(theme.color(ColorToken::SurfaceMuted))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.0 * FONT_SANS.size_adjust))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(
                        Icon::hidden(IconName::ShieldCheck)
                            .size(13.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    )
                    .child(
                        div()
                            .id("signin-methods")
                            .role(Role::Heading)
                            .aria_level(3)
                            .aria_label(m::settings_security_2fa_methods())
                            .child(m::settings_security_2fa_methods()),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.color(ColorToken::FgMuted))
                            .child(Text::new(
                                "signin-methods-note".into(),
                                m::settings_security_2fa_methods_note().into(),
                            )),
                    ),
            );
        match &self.phase {
            Phase::Loading => {
                card = card.child(
                    LoadState::loading("signin-loading", m::settings_security_2fa_loading())
                        .rows(2)
                        .theme(theme),
                );
            }
            Phase::Failed => {
                let retry = this.clone();
                card = card.child(
                    LoadState::error("signin-failed", m::settings_security_2fa_load_failed())
                        .on_retry(move |_, _, cx| {
                            let _ = retry.update(cx, |this, cx| this.load(cx));
                        })
                        .theme(theme),
                );
            }
            Phase::Loaded(status) => {
                let status = status.clone();
                card = card.children(self.factor_rows(&status, theme, cx));
            }
        }
        div().child(card).children(self.dialog(theme, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_needs_a_new_non_empty_name() {
        assert!(rename_ready("Mac", "Work Mac"));
        assert!(!rename_ready("Mac", "  Mac "));
        assert!(!rename_ready("Mac", "   "));
        assert!(!rename_ready(
            "Mac",
            &"x".repeat(crate::webauthn::KEY_NAME_MAX_LENGTH + 1)
        ));
    }
}
