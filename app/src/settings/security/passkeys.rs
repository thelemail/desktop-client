use gpui_kit::{
    AnyElement, Context, EventEmitter, IntoElement, ParentElement, Render, SharedString, Task,
    Text, Window, div,
};
use thelemail_core::api::passkeys::{MAX_PASSKEYS, Passkey, Passkeys};
use thelemail_core::credential_migration::{ChangeError, passkey};
use thelemail_core::passkeys;
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::LoadState;
use thelemail_ui::overlay::{ConfirmDialog, ConfirmTone};
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};

use super::{Ctx, Launch, SecurityEvent, date_style, fmt_date};
use crate::account_head::blocked_message;
use crate::services::Services;
use crate::settings::task;

pub struct PasskeysCard {
    ctx: Ctx,
    list: Option<Passkeys>,
    failed: bool,
    removing: Option<Passkey>,
    busy: bool,
    error: Option<&'static str>,
    _load: Option<Task<()>>,
}

impl EventEmitter<SecurityEvent> for PasskeysCard {}

fn remove_message(err: ChangeError) -> Option<&'static str> {
    match err {
        ChangeError::ConfirmNeeded => None,
        ChangeError::Head(blocked) => Some(blocked_message(blocked)),
        ChangeError::Locked => Some(m::settings_ceremony_password_err_locked()),
        ChangeError::RateLimited => Some(m::settings_security_rate_limited()),
        _ => Some(m::settings_passkeys_remove_failed()),
    }
}

impl PasskeysCard {
    pub fn new(ctx: Ctx, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            ctx,
            list: None,
            failed: false,
            removing: None,
            busy: false,
            error: None,
            _load: None,
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        self._load = Some(task::run(
            cx,
            async move { passkeys::list(&core, &account_id).await },
            |this, result, cx| {
                this.failed = result.is_err();
                match result {
                    Ok(list) => this.list = Some(list),
                    Err(err) => tracing::warn!("passkeys: the list did not load: {err}"),
                }
                cx.notify();
            },
        ));
    }

    fn ask(&mut self, passkey: Passkey, cx: &mut Context<Self>) {
        self.error = None;
        self.removing = Some(passkey);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.removing = None;
            cx.notify();
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.removing.as_ref().filter(|_| !self.busy) else {
            return;
        };
        let passkey_id = target.passkey_id.clone();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        self.busy = true;
        self.error = None;
        cx.notify();
        task::run(
            cx,
            async move { passkey::remove(&core, &account_id, &passkey_id).await },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.removing = None;
                        cx.emit(SecurityEvent::Touched);
                    }
                    Err(err) => {
                        tracing::warn!("passkeys: removal failed: {err}");
                        this.error = remove_message(err);
                    }
                }
                this.load(cx);
                cx.notify();
            },
        )
        .detach();
    }

    fn meta(&self, passkey: &Passkey, cx: &Context<Self>) -> String {
        let style = date_style(&self.ctx.account_id, cx);
        let added = fmt_date(Some(&passkey.created_at), &style);
        let mut parts = vec![m::settings_security_key_added(added)];
        if let Some(used) = passkey.last_used_at.as_deref() {
            let used = fmt_date(Some(used), &style);
            parts.push(m::settings_security_key_last_used(used));
        }
        if passkey.synced {
            parts.push(m::settings_security_key_synced().to_owned());
        }
        parts.join(" · ")
    }

    fn row(&self, passkey: &Passkey, theme: Theme, cx: &Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let target = passkey.clone();
        let id = &passkey.passkey_id;
        SettingsRow::new(SharedString::from(format!("passkey-{id}")))
            .icon(IconName::Passkey)
            .title(passkey.name.clone())
            .description(self.meta(passkey, cx))
            .control(
                Button::new(SharedString::from(format!("passkey-remove-{id}")))
                    .ghost()
                    .size(Size::Sm)
                    .label(m::common_remove())
                    .accessibility_label(format!("{}: {}", m::common_remove(), passkey.name))
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.ask(target.clone(), cx));
                    }),
            )
            .theme(theme)
            .into_any_element()
    }

    fn add_row(&self, full: bool, theme: Theme, cx: &Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        SettingsRow::new("passkey-add-row")
            .icon(IconName::Passkey)
            .title(m::settings_passkeys_add_title())
            .description(if full {
                m::settings_passkeys_full(MAX_PASSKEYS)
            } else {
                m::settings_passkeys_desc().to_owned()
            })
            .control(
                Button::new("passkey-add")
                    .tonal()
                    .size(Size::Sm)
                    .icon(IconName::Add)
                    .label(m::settings_passkeys_add())
                    .disabled(full)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.ctx.launch(Launch::Passkey, window, cx);
                        });
                    }),
            )
            .theme(theme)
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let target = self.removing.as_ref()?;
        let confirm = cx.weak_entity();
        let close = confirm.clone();
        Some(
            ConfirmDialog::new(
                "passkey-remove",
                m::settings_passkeys_remove_title(&target.name),
                m::settings_passkeys_remove_confirm(),
            )
            .open(true)
            .tone(ConfirmTone::Danger)
            .icon(IconName::Passkey)
            .busy(self.busy)
            .error(self.error)
            .theme(theme)
            .child(div().child(Text::new(
                "passkey-remove-desc".into(),
                m::settings_passkeys_remove_desc().into(),
            )))
            .on_confirm(move |_, cx| {
                let _ = confirm.update(cx, |this, cx| this.remove(cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| this.close(cx));
            })
            .into_any_element(),
        )
    }
}

impl Render for PasskeysCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let shown = self
            .list
            .as_ref()
            .filter(|l| l.available || !l.passkeys.is_empty());
        if !self.failed && shown.is_none() {
            return div();
        }
        let mut card = SettingsCard::new("passkeys-card")
            .title(m::settings_passkeys_title())
            .theme(theme);
        if self.failed {
            let retry = cx.weak_entity();
            card = card.child(
                LoadState::error("passkeys-failed", m::settings_passkeys_load_failed())
                    .on_retry(move |_, _, cx| {
                        let _ = retry.update(cx, |this, cx| this.load(cx));
                    })
                    .theme(theme),
            );
        }
        if let Some(list) = shown {
            card = card.children(list.passkeys.iter().map(|p| self.row(p, theme, cx)));
            if list.available && passkeys::supported() {
                card = card.child(self.add_row(list.is_full(), theme, cx));
            }
        }
        div().child(card).children(self.dialog(theme, cx))
    }
}
