use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, ElementId, FontWeight, IntoElement, ParentElement,
    Render, SharedString, Styled, Task, Text, Window, div,
};
use thelemail_core::account;
use thelemail_core::account_keys::{self, Overview, Verification};
use thelemail_core::api::me::{KeyRotationBlocker, Me, PqOutdatedSession};
use thelemail_core::api::sessions::{self, Session};
use thelemail_core::postquantum::{self, Activation};
use thelemail_core::trust::format::{fingerprint_hex, key_id_hex, relative};
use thelemail_i18n::m;
use thelemail_keystore::GetPublicKeyResponse;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::settings::{SettingsCard, SettingsRow};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD};
use thelemail_ui::zoom::px;

use super::sessions::now_millis;
use super::{Ctx, Launch, action_error, declined, millis};
use crate::services::Services;
use crate::settings::task;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outdated {
    pub session: PqOutdatedSession,
    pub last_used_at: Option<String>,
}

pub fn outdated_devices(
    outdated: &[PqOutdatedSession],
    sessions: Option<&[Session]>,
) -> (Vec<Outdated>, bool) {
    let mut others = Vec::new();
    let mut this_device = false;
    for session in outdated {
        let known = sessions.and_then(|all| all.iter().find(|s| s.id == session.id));
        if known.is_some_and(|s| s.current) {
            this_device = true;
            continue;
        }
        others.push(Outdated {
            session: session.clone(),
            last_used_at: known.and_then(|s| s.last_used_at.clone()),
        });
    }
    others.sort_by_key(|d| {
        std::cmp::Reverse(d.last_used_at.as_deref().and_then(millis).unwrap_or(0))
    });
    (others, this_device)
}

pub fn app_name(app: &str) -> &'static str {
    match app {
        "web" => m::settings_security_pq_app_web(),
        "desktop" => m::settings_security_pq_app_desktop(),
        "ios" => m::settings_security_pq_app_ios(),
        "android" => m::settings_security_pq_app_android(),
        _ => m::settings_security_pq_app_mobile(),
    }
}

pub fn rotation_blocker(overview: Option<&Overview>, me: Option<&Me>) -> Option<&'static str> {
    if overview.is_some_and(|o| o.legacy_sign_in) {
        return Some(m::settings_security_rotate_blocked_sign_in());
    }
    match me.and_then(|me| me.key_rotation_blocker.as_ref()) {
        Some(KeyRotationBlocker::RecoveryUpgradeRequired) => {
            Some(m::settings_security_rotate_blocked_recovery())
        }
        Some(_) => Some(m::settings_security_rotate_blocked_sign_in()),
        None => None,
    }
}

pub struct Keys {
    ctx: Ctx,
    overview: Option<Overview>,
    loading: bool,
    turning_on: bool,
    turn_on_failed: bool,
    sessions: Option<Vec<Session>>,
    sessions_for: String,
    signing_out: Option<Outdated>,
    sign_out_busy: bool,
    sign_out_error: Option<&'static str>,
    export_failed: bool,
    seq: u64,
    _load: Option<Task<()>>,
}

impl Keys {
    pub fn new(ctx: Ctx, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            ctx,
            overview: None,
            loading: false,
            turning_on: false,
            turn_on_failed: false,
            sessions: None,
            sessions_for: String::new(),
            signing_out: None,
            sign_out_busy: false,
            sign_out_error: None,
            export_failed: false,
            seq: 0,
            _load: None,
        };
        this.load(cx);
        this
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let seq = self.seq;
        self.loading = true;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        self._load = Some(task::run(
            cx,
            async move { account_keys::overview(&core, &account_id).await },
            move |this, overview, cx| {
                if this.seq != seq {
                    return;
                }
                this.loading = false;
                this.overview = Some(overview);
                cx.notify();
            },
        ));
    }

    fn profile(&self, cx: &App) -> Option<Me> {
        cx.global::<Services>()
            .core()
            .account()
            .profile(&self.ctx.account_id)
            .data()
            .cloned()
    }

    fn reload_profile(&self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::load_profile(&core, &account_id).await });
    }

    fn sync_sessions(&mut self, me: Option<&Me>, cx: &mut Context<Self>) {
        let wanted = me
            .filter(|me| me.pq_admission_blocker.as_deref() == Some("device_outdated"))
            .map(|me| {
                me.pq_outdated_sessions
                    .iter()
                    .map(|s| s.id.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            })
            .unwrap_or_default();
        if wanted == self.sessions_for {
            return;
        }
        self.sessions_for = wanted.clone();
        if wanted.is_empty() {
            return;
        }
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { sessions::list(core.api(), &account_id).await },
            move |this, result, cx| {
                if this.sessions_for != wanted {
                    return;
                }
                this.sessions = result.ok();
                cx.notify();
            },
        )
        .detach();
    }

    fn turn_on(&mut self, cx: &mut Context<Self>) {
        if self.turning_on {
            return;
        }
        self.turning_on = true;
        self.turn_on_failed = false;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move {
                let outcome = postquantum::activate(&core, &account_id).await;
                account::load_profile(&core, &account_id).await;
                outcome
            },
            |this, outcome, cx| {
                this.turning_on = false;
                this.turn_on_failed =
                    matches!(outcome, Activation::Failed | Activation::Unavailable);
                this.load(cx);
            },
        )
        .detach();
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        let Some(device) = self.signing_out.clone() else {
            return;
        };
        self.sign_out_busy = true;
        self.sign_out_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        task::run(
            cx,
            async move { sessions::revoke(core.api(), &account_id, &device.session.id).await },
            |this, result, cx| {
                this.sign_out_busy = false;
                match result {
                    Ok(()) => {
                        this.signing_out = None;
                        this.sessions_for.clear();
                        this.reload_profile(cx);
                    }
                    Err(err) if declined(&err) => this.signing_out = None,
                    Err(err) => {
                        tracing::warn!("post-quantum: signing out a device failed: {err}");
                        this.sign_out_error = Some(action_error(
                            &err,
                            m::settings_security_pq_sign_out_failed(),
                        ));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let GetPublicKeyResponse::Ok {
            public_key_armored, ..
        } = core.keystore().get_public_key(&self.ctx.account_id)
        else {
            self.export_failed = true;
            cx.notify();
            return;
        };
        self.export_failed = false;
        let name = format!(
            "{}.asc",
            if self.ctx.email.is_empty() {
                "thelemail"
            } else {
                &self.ctx.email
            }
        );
        let directory = crate::secure::default_directory();
        let chosen = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.export_failed = true;
                        cx.notify();
                    });
                    return;
                }
            };
            let written = cx
                .background_executor()
                .spawn(async move { std::fs::write(&path, public_key_armored.as_bytes()) })
                .await;
            if let Err(err) = written {
                tracing::warn!("keys: exporting the public key failed: {err}");
                let _ = this.update(cx, |this, cx| {
                    this.export_failed = true;
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

fn meta(theme: Theme) -> gpui_kit::Div {
    div()
        .text_size(px(12.5))
        .text_color(theme.color(ColorToken::FgMuted))
}

fn codeblock(id: &'static str, hex: &str, theme: Theme) -> impl IntoElement {
    let copy = hex.to_owned();
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(RADIUS_MD))
        .bg(theme.color(ColorToken::BgSunken))
        .border_1()
        .border_color(theme.color(ColorToken::Border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_family(FONT_MONO.name)
                .text_size(px(12.5 * FONT_MONO.size_adjust))
                .text_color(theme.color(ColorToken::Fg))
                .child(Text::new("fingerprint".into(), fingerprint_hex(hex).into())),
        )
        .child(
            Button::new(id)
                .ghost()
                .size(Size::Sm)
                .icon(IconName::Copy)
                .label(m::common_copy())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                }),
        )
}

impl Keys {
    fn verification_banner(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let overview = self.overview.as_ref()?;
        let mismatch = match overview.verification {
            Verification::Unverified => true,
            Verification::Unreachable => false,
            _ => return None,
        };
        let this = cx.weak_entity();
        Some(
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .px(px(18.0))
                .py(px(14.0))
                .border_b_1()
                .border_color(theme.color(ColorToken::Border))
                .bg(theme.color(ColorToken::Danger100))
                .text_color(theme.color(ColorToken::Danger700))
                .text_size(px(13.0))
                .child(
                    div().pt(px(2.0)).child(
                        Icon::hidden(IconName::TriangleExclamation)
                            .size(16.0)
                            .color(theme.color(ColorToken::Danger700)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div().font_weight(FontWeight::SEMIBOLD).child(Text::new(
                                "keys-verify-title".into(),
                                if mismatch {
                                    m::settings_security_key_unverified_title()
                                } else {
                                    m::settings_security_key_unchecked_title()
                                }
                                .into(),
                            )),
                        )
                        .child(
                            div().child(Text::new(
                                "keys-verify-desc".into(),
                                if mismatch {
                                    m::settings_security_key_unverified()
                                } else {
                                    m::settings_security_key_unchecked()
                                }
                                .into(),
                            )),
                        )
                        .child(
                            Button::new("keys-verify-retry")
                                .variant(Variant::Neutral)
                                .size(Size::Sm)
                                .label(m::common_retry())
                                .disabled(self.loading)
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.load(cx));
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    fn fingerprint_row(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut row = SettingsRow::new("keys-fingerprint")
            .title(m::settings_security_fingerprint())
            .description(m::settings_security_fingerprint_desc())
            .theme(theme);
        match &self.overview {
            Some(o) if o.current.is_some() => {
                let current = o.current.as_ref().expect("current key");
                row = row
                    .child(codeblock("keys-copy", &current.fingerprint_hex, theme))
                    .child(meta(theme).child(Text::new(
                        "version".into(),
                        m::settings_security_key_version(current.key_version.to_string()).into(),
                    )));
                if !o.history.is_empty() {
                    let earlier = o
                        .history
                        .iter()
                        .map(|k| format!("v{} · {}", k.key_version, key_id_hex(&k.fingerprint_hex)))
                        .collect::<Vec<_>>()
                        .join("   ");
                    row = row.child(
                        meta(theme)
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(Text::new(
                                "earlier-label".into(),
                                m::settings_security_earlier_keys().into(),
                            ))
                            .child(
                                div()
                                    .font_family(FONT_MONO.name)
                                    .text_color(theme.color(ColorToken::Fg))
                                    .child(Text::new("earlier".into(), earlier.into())),
                            ),
                    );
                }
            }
            Some(o) if o.locked => {
                row = row.child(meta(theme).child(Text::new(
                    "locked".into(),
                    m::settings_security_fingerprint_locked().into(),
                )));
            }
            _ => {
                row = row.child(
                    meta(theme).child(Text::new("loading".into(), m::common_loading().into())),
                )
            }
        }
        if self.overview.as_ref().is_some_and(|o| o.incomplete) {
            let this = cx.weak_entity();
            row = row.child(
                meta(theme)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_color(theme.color(ColorToken::Warning700))
                    .child(Text::new(
                        "incomplete".into(),
                        m::settings_security_keys_incomplete().into(),
                    ))
                    .child(
                        Button::new("keys-incomplete-retry")
                            .ghost()
                            .size(Size::Sm)
                            .label(m::common_retry())
                            .disabled(self.loading)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| this.load(cx));
                            }),
                    ),
            );
        }
        row.into_any_element()
    }

    fn post_quantum_row(
        &self,
        me: Option<&Me>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = SettingsRow::new("keys-pq")
            .title(m::settings_security_pq_title())
            .description(m::settings_security_pq_password_caveat())
            .theme(theme);
        let badge = |label: &'static str, tone: BadgeTone| {
            div().child(Badge::new("keys-pq-state", label).tone(tone).theme(theme))
        };
        let note = |id: &'static str, text: &'static str| {
            meta(theme).child(Text::new(id.into(), text.into()))
        };
        let Some(me) = me else {
            return row
                .child(note("loading", m::common_loading()))
                .into_any_element();
        };
        if me.mail_write_profile.as_deref() == Some("mail-pq-v1") {
            let overview = self.overview.as_ref();
            let confirmed = overview
                .is_some_and(|o| o.verification == Verification::Verified && o.pq.is_some());
            let pending = overview.is_none_or(|o| {
                o.verification == Verification::Unknown && !o.locked && !o.incomplete
            });
            return if confirmed {
                row.child(badge(
                    m::settings_security_pq_profile_pq(),
                    BadgeTone::Success,
                ))
            } else if pending {
                row.child(note("loading", m::common_loading()))
            } else {
                row.child(badge(
                    m::settings_security_pq_profile_unconfirmed(),
                    BadgeTone::Warning,
                ))
                .child(note("unconfirmed", m::settings_security_pq_unconfirmed()))
            }
            .into_any_element();
        }
        let row = row.child(badge(
            m::settings_security_pq_profile_classic(),
            BadgeTone::Neutral,
        ));
        match me.pq_admission_blocker.as_deref() {
            Some("device_outdated") => {
                let (others, this_device) =
                    outdated_devices(&me.pq_outdated_sessions, self.sessions.as_deref());
                let now = now_millis();
                let list = others.into_iter().map(|device| {
                    let this = cx.weak_entity();
                    let id = device.session.id.clone();
                    let picked = device.clone();
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .text_size(px(13.0))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(4.0))
                                        .child(Text::new(
                                            ElementId::Name(format!("keys-pq-{id}-app").into()),
                                            app_name(&device.session.app).into(),
                                        ))
                                        .child("·")
                                        .child(
                                            div().font_family(FONT_MONO.name).child(Text::new(
                                                ElementId::Name(
                                                    format!("keys-pq-{id}-version").into(),
                                                ),
                                                device
                                                    .session
                                                    .version
                                                    .clone()
                                                    .unwrap_or_else(|| {
                                                        m::settings_security_pq_version_unknown()
                                                            .to_owned()
                                                    })
                                                    .into(),
                                            )),
                                        ),
                                )
                                .when_some(
                                    device.last_used_at.as_deref().and_then(millis),
                                    |el, at| {
                                        el.child(
                                            meta(theme).child(Text::new(
                                                ElementId::Name(
                                                    format!("keys-pq-{id}-last").into(),
                                                ),
                                                m::settings_security_session_last_active(relative(
                                                    at, now,
                                                ))
                                                .into(),
                                            )),
                                        )
                                    },
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("keys-pq-out-{id}")))
                                .ghost()
                                .size(Size::Sm)
                                .label(m::settings_security_sign_out())
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    let picked = picked.clone();
                                    let _ = this.update(cx, |this, cx| {
                                        this.sign_out_error = None;
                                        this.signing_out = Some(picked);
                                        cx.notify();
                                    });
                                }),
                        )
                });
                row.child(note("outdated", m::settings_security_pq_outdated()))
                    .child(div().flex().flex_col().children(list))
                    .when(this_device, |row| {
                        row.child(note(
                            "outdated-this-device",
                            m::settings_security_pq_outdated_this_device(),
                        ))
                    })
                    .into_any_element()
            }
            Some("rollout_stopped") => row
                .child(note("paused", m::settings_security_pq_paused()))
                .into_any_element(),
            Some(_) => row
                .child(note("unavailable", m::settings_security_pq_unavailable()))
                .into_any_element(),
            None => {
                let this = cx.weak_entity();
                row.child(note("ready", m::settings_security_pq_ready()))
                    .child(
                        div().pt(px(6.0)).child(
                            Button::new("keys-pq-turn-on")
                                .tonal()
                                .size(Size::Sm)
                                .label(m::settings_security_pq_turn_on())
                                .busy(self.turning_on)
                                .busy_label(m::settings_security_pq_turning_on())
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.turn_on(cx));
                                }),
                        ),
                    )
                    .when(self.turn_on_failed, |row| {
                        row.child(
                            meta(theme)
                                .text_color(theme.color(ColorToken::Warning700))
                                .child(Text::new(
                                    "failed".into(),
                                    m::settings_security_pq_failed().into(),
                                )),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

impl Render for Keys {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let me = self.profile(cx);
        self.sync_sessions(me.as_ref(), cx);
        let mut card = SettingsCard::new("keys-card")
            .title(m::settings_security_keys_title())
            .badge(
                Badge::new("keys-advanced", m::settings_security_advanced())
                    .tone(BadgeTone::Neutral)
                    .theme(theme),
            )
            .theme(theme);
        if let Some(banner) = self.verification_banner(theme, cx) {
            card = card.child(banner);
        }
        card = card
            .child(self.fingerprint_row(theme, cx))
            .child(self.post_quantum_row(me.as_ref(), theme, cx));
        if let Some(pq) = self.overview.as_ref().and_then(|o| o.pq.clone()) {
            card = card.child(
                SettingsRow::new("keys-pq-fingerprint")
                    .title(m::settings_security_pq_fingerprint())
                    .description(m::settings_security_pq_fingerprint_desc())
                    .child(codeblock("keys-pq-copy", &pq.fingerprint_hex, theme))
                    .child(meta(theme).child(Text::new(
                        "version".into(),
                        m::settings_security_key_version(pq.key_version.to_string()).into(),
                    )))
                    .theme(theme),
            );
        }
        let rotate = SettingsRow::new("keys-rotate")
            .icon(IconName::ArrowsRotate)
            .title(m::settings_security_rotate_title())
            .theme(theme);
        card = card.child(
            match rotation_blocker(self.overview.as_ref(), me.as_ref()) {
                Some(reason) => rotate.description(reason),
                None => {
                    let ctx = self.ctx.clone();
                    rotate
                        .description(m::settings_security_rotate_desc())
                        .control(
                            Button::new("keys-rotate-go")
                                .variant(Variant::Neutral)
                                .size(Size::Sm)
                                .label(m::settings_security_rotate_cta())
                                .trailing(IconName::ArrowRight)
                                .theme(theme)
                                .on_click(move |_, window, cx| {
                                    ctx.launch(Launch::Keys, window, cx);
                                }),
                        )
                }
            },
        );
        let has_key = self.overview.as_ref().is_some_and(|o| o.current.is_some());
        let export = cx.weak_entity();
        card = card.child(
            SettingsRow::new("keys-export")
                .title(m::settings_security_export_title())
                .description(m::settings_security_export_desc())
                .control(
                    Button::new("keys-export-go")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .icon(IconName::Download)
                        .label(m::settings_security_export_key())
                        .disabled(!has_key)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = export.update(cx, |this, cx| this.export(window, cx));
                        }),
                )
                .when(self.export_failed, |row| {
                    row.child(
                        meta(theme)
                            .text_color(theme.color(ColorToken::Danger700))
                            .child(Text::new(
                                "export-failed".into(),
                                m::recovery_start_save_failed().into(),
                            )),
                    )
                })
                .theme(theme),
        );
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        div()
            .child(card)
            .when_some(self.signing_out.clone(), |el, device| {
                el.child(
                    ConfirmDialog::new(
                        "keys-pq-sign-out",
                        m::settings_security_pq_sign_out_title(),
                        m::settings_security_sign_out(),
                    )
                    .open(true)
                    .danger()
                    .icon(IconName::ArrowRightFromBracket)
                    .busy(self.sign_out_busy)
                    .error(self.sign_out_error)
                    .theme(theme)
                    .child(div().child(Text::new(
                        "keys-pq-sign-out-desc".into(),
                        m::settings_security_pq_sign_out_desc(app_name(&device.session.app)).into(),
                    )))
                    .on_confirm(move |_, cx| {
                        let _ = confirm.update(cx, |this, cx| this.sign_out(cx));
                    })
                    .on_close(move |_, cx| {
                        let _ = close.update(cx, |this, cx| {
                            if !this.sign_out_busy {
                                this.signing_out = None;
                                cx.notify();
                            }
                        });
                    }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outdated(id: &str) -> PqOutdatedSession {
        PqOutdatedSession {
            id: id.to_owned(),
            app: "ios".to_owned(),
            version: None,
        }
    }

    fn session(id: &str, current: bool, last: Option<&str>) -> Session {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "client": "mobile",
            "createdAt": "2026-01-01T00:00:00Z",
            "lastUsedAt": last,
            "current": current
        }))
        .expect("session")
    }

    #[test]
    fn this_device_is_told_apart_and_the_rest_sort_by_last_use() {
        let all = [
            session("a", false, Some("2026-02-01T00:00:00Z")),
            session("b", true, None),
            session("c", false, Some("2026-03-01T00:00:00Z")),
        ];
        let (others, this_device) =
            outdated_devices(&[outdated("a"), outdated("b"), outdated("c")], Some(&all));
        assert!(this_device);
        assert_eq!(
            others
                .iter()
                .map(|d| d.session.id.as_str())
                .collect::<Vec<_>>(),
            ["c", "a"]
        );
    }

    #[test]
    fn unknown_sessions_still_list() {
        let (others, this_device) = outdated_devices(&[outdated("x")], None);
        assert!(!this_device);
        assert_eq!(others.len(), 1);
    }
}
