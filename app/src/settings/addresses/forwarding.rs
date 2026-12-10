use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::account_keys;
use thelemail_core::addresses::delegates::{self, DeliveryTone};
use thelemail_core::api::ApiError;
use thelemail_core::api::read_delegations::{ForwardingMode, ForwardingState, ReadDelegation};
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeStatus, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{Checkbox, Mark};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{ConfirmDialog, DropdownMenu, MenuEntry, MenuItem};
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsNote, UpgradeNudge};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::delegations::{flash, group_key_id, points};
use super::forwarding_ceremony::ForwardingCeremony;
use super::{Ctx, current, mono, text, watch};
use crate::services::Services;
use crate::settings::ceremony::Kind;
use crate::settings::task;

#[derive(Clone, Copy)]
enum Action {
    Resend,
    Pause,
    Resume,
}

pub struct Forwarding {
    ctx: Ctx,
    address_id: String,
    post_quantum: bool,
    busy_id: Option<String>,
    flash: Option<SharedString>,
    revoking: Option<ReadDelegation>,
    ack: bool,
    revoke_busy: bool,
    revoke_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut App) -> Entity<Forwarding> {
    cx.new(|cx| Forwarding::new(ctx, address_id, window, cx))
}

fn refusal(err: &ApiError) -> Option<SharedString> {
    if !err.is_refusal() && !matches!(err, ApiError::RateLimited { .. }) {
        return None;
    }
    err.body()
        .map(|b| b.message.trim().to_owned())
        .filter(|t| !t.is_empty())
        .map(SharedString::from)
}

impl Forwarding {
    fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![watch(ctx.account_id.clone(), window, cx)];
        let core = cx.global::<Services>().core().clone();
        let account = ctx.account_id.clone();
        task::run(
            cx,
            async move { account_keys::post_quantum_confirmed(&core, &account).await },
            |this, confirmed, cx| {
                this.post_quantum = confirmed;
                cx.notify();
            },
        )
        .detach();
        Self {
            ctx,
            address_id,
            post_quantum: false,
            busy_id: None,
            flash: None,
            revoking: None,
            ack: false,
            revoke_busy: false,
            revoke_error: None,
            _subscriptions: subscriptions,
        }
    }

    fn launch(
        &mut self,
        email: String,
        rotating: Option<ReadDelegation>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flash = None;
        let (account_id, address_id) = (self.ctx.account_id.clone(), self.address_id.clone());
        let view = cx
            .new(|cx| ForwardingCeremony::new(account_id, address_id, email, rotating, window, cx));
        self.ctx
            .host
            .update(cx, |host, cx| host.launch(Kind::Forwarding, view, cx));
    }

    fn act(&mut self, d: &ReadDelegation, action: Action, cx: &mut Context<Self>) {
        if self.busy_id.is_some() {
            return;
        }
        self.busy_id = Some(d.id.clone());
        self.flash = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (account_id, address_id) = (self.ctx.account_id.clone(), self.address_id.clone());
        let id = d.id.clone();
        let done: SharedString = match action {
            Action::Resend => m::settings_forwarding_resend_done(&d.destination).into(),
            Action::Pause => m::settings_forwarding_paused_done(&d.label).into(),
            Action::Resume => m::settings_forwarding_resumed_done(&d.label).into(),
        };
        task::run(
            cx,
            async move {
                match action {
                    Action::Resend => {
                        delegates::resend_confirmation(&core, &account_id, &address_id, &id).await
                    }
                    Action::Pause => {
                        delegates::pause_forwarding(&core, &account_id, &address_id, &id).await
                    }
                    Action::Resume => {
                        delegates::resume_forwarding(&core, &account_id, &address_id, &id).await
                    }
                }
            },
            move |this, result, cx| {
                this.busy_id = None;
                this.flash = Some(match result {
                    Ok(()) => done,
                    Err(err) => {
                        tracing::warn!("forwarding action: {err}");
                        refusal(&err)
                            .unwrap_or_else(|| m::settings_forwarding_action_failed().into())
                    }
                });
                cx.notify();
            },
        )
        .detach();
    }

    fn open_revoke(&mut self, d: ReadDelegation, cx: &mut Context<Self>) {
        self.revoking = Some(d);
        self.ack = false;
        self.revoke_error = None;
        cx.notify();
    }

    fn revoke(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.revoking.clone() else {
            return;
        };
        if self.revoke_busy {
            return;
        }
        self.revoke_busy = true;
        self.revoke_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (account_id, address_id) = (self.ctx.account_id.clone(), self.address_id.clone());
        let id = target.id.clone();
        task::run(
            cx,
            async move { delegates::revoke_forwarding(&core, &account_id, &address_id, &id).await },
            move |this, result, cx| {
                this.revoke_busy = false;
                match result {
                    Ok(_) => {
                        this.revoking = None;
                        this.flash =
                            Some(m::settings_forwarding_revoked_done(&target.label).into());
                    }
                    Err(err) => {
                        tracing::warn!("forwarding revoke: {err}");
                        this.revoke_error = Some(
                            refusal(&err)
                                .unwrap_or_else(|| m::settings_forwarding_revoke_failed().into()),
                        );
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn delivery(d: &ReadDelegation) -> Option<(String, ColorToken)> {
        let summary = delegates::summarise(d);
        if let Some(latest) = &summary.latest {
            let mut line =
                m::settings_forwarding_last_message(delegates::delivery_label(&latest.status));
            if summary.failed > 0 || summary.skipped > 0 {
                line.push_str(" · ");
                line.push_str(&m::settings_forwarding_recent_summary(
                    summary.delivered as u64,
                    summary.failed as u64,
                    summary.skipped as u64,
                ));
            }
            let color = match delegates::delivery_tone(&latest.status) {
                DeliveryTone::Ok => ColorToken::Success700,
                DeliveryTone::Warn => ColorToken::Warning700,
                DeliveryTone::Neutral => ColorToken::FgMuted,
            };
            return Some((line, color));
        }
        match d.state {
            ForwardingState::Active => Some((
                m::settings_forwarding_nothing_yet().to_owned(),
                ColorToken::FgMuted,
            )),
            ForwardingState::PendingVerification => Some((
                m::settings_forwarding_waiting_link(&d.destination),
                ColorToken::FgMuted,
            )),
            _ => None,
        }
    }

    fn row(
        &self,
        d: &ReadDelegation,
        email: &str,
        blocked: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = |tag: &str| SharedString::from(format!("forwarding-{}-{tag}", d.id));
        let (label, tone, dot) = match d.state {
            ForwardingState::Active => (
                m::settings_forwarding_badge_active(),
                BadgeTone::Success,
                BadgeStatus::Success,
            ),
            ForwardingState::PendingVerification => (
                m::settings_forwarding_badge_pending(),
                BadgeTone::Info,
                BadgeStatus::Info,
            ),
            ForwardingState::Paused => (
                m::settings_forwarding_badge_paused(),
                BadgeTone::Neutral,
                BadgeStatus::Neutral,
            ),
            ForwardingState::Revoked | ForwardingState::Unknown => (
                m::settings_forwarding_badge_off(),
                BadgeTone::Warning,
                BadgeStatus::Warning,
            ),
        };
        let plain = d.mode == ForwardingMode::Plain;
        let classical = delegates::classical_copy(self.post_quantum, d);
        let key_line = if plain {
            Some(m::settings_forwarding_key_plain().to_owned())
        } else {
            d.encryption_key_fingerprint.as_deref().map(group_key_id)
        };
        let busy = self.busy_id.as_deref() == Some(d.id.as_str());
        let mut badges = vec![
            Badge::new(id("state"), label)
                .tone(tone)
                .status(dot)
                .theme(theme)
                .into_any_element(),
        ];
        if plain {
            badges.push(
                Badge::new(id("plain"), m::settings_forwarding_badge_plain())
                    .tone(BadgeTone::Neutral)
                    .theme(theme)
                    .into_any_element(),
            );
        }
        if classical {
            badges.push(
                Badge::new(id("classical"), m::settings_forwarding_badge_classical())
                    .tone(BadgeTone::Neutral)
                    .theme(theme)
                    .into_any_element(),
            );
        }
        let info = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        text(13.5, ColorToken::FgStrong, theme)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(Text::new(id("label").into(), d.label.clone().into())),
                    )
                    .children(badges),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Icon::hidden(IconName::ArrowRight)
                            .size(12.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    )
                    .child(mono(12.0, ColorToken::Fg, theme).child(Text::new(
                        id("destination").into(),
                        d.destination.clone().into(),
                    )))
                    .when_some(key_line, |el, key| {
                        el.child(text(12.0, ColorToken::FgMuted, theme).child("·"))
                            .child(
                                mono(12.0, ColorToken::FgMuted, theme)
                                    .child(Text::new(id("key").into(), key.into())),
                            )
                    }),
            )
            .when_some(Self::delivery(d), |el, (line, color)| {
                el.child(
                    text(12.0, color, theme).child(Text::new(id("delivery").into(), line.into())),
                )
            })
            .when(classical, |el| {
                el.child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                    id("classical-note").into(),
                    m::settings_forwarding_classical_note().into(),
                )))
            });
        let mut actions = div().flex().items_center().gap(px(4.0));
        if d.state != ForwardingState::Revoked {
            let this = cx.weak_entity();
            let target = d.clone();
            match d.state {
                ForwardingState::PendingVerification => {
                    actions = actions.child(
                        Button::new(id("resend"))
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Envelope)
                            .label(m::settings_forwarding_resend())
                            .disabled(busy || blocked)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.act(&target, Action::Resend, cx));
                            }),
                    );
                }
                ForwardingState::Active => {
                    actions = actions.child(
                        Button::new(id("pause"))
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Pause)
                            .label(m::settings_forwarding_pause())
                            .disabled(busy)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.act(&target, Action::Pause, cx));
                            }),
                    );
                }
                ForwardingState::Paused => {
                    actions = actions.child(
                        Button::new(id("resume"))
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Play)
                            .label(m::settings_forwarding_resume())
                            .disabled(busy || blocked)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this
                                    .update(cx, |this, cx| this.act(&target, Action::Resume, cx));
                            }),
                    );
                }
                _ => {}
            }
            let mut entries = Vec::new();
            if !plain && !blocked {
                let this = cx.weak_entity();
                let target = d.clone();
                let email = email.to_owned();
                entries.push(MenuEntry::from(
                    MenuItem::new(m::settings_forwarding_replace_key())
                        .icon(IconName::RotateRight)
                        .on_select(move |window, cx| {
                            let (email, target) = (email.clone(), target.clone());
                            let _ = this.update(cx, |this, cx| {
                                this.launch(email, Some(target), window, cx)
                            });
                        }),
                ));
            }
            let this = cx.weak_entity();
            let target = d.clone();
            entries.push(MenuEntry::from(
                MenuItem::new(m::settings_forwarding_turn_off())
                    .icon(IconName::TrashCan)
                    .danger()
                    .on_select(move |_, cx| {
                        let target = target.clone();
                        let _ = this.update(cx, |this, cx| this.open_revoke(target, cx));
                    }),
            ));
            let trigger = id("menu-trigger");
            actions = actions.child(
                DropdownMenu::new(id("menu"))
                    .width(220.0)
                    .theme(theme)
                    .entries(entries)
                    .trigger(move |open, toggle, focus| {
                        Button::new(trigger)
                            .track_focus(&focus)
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .icon(IconName::Ellipsis)
                            .expanded(open)
                            .tooltip(m::settings_forwarding_actions())
                            .theme(theme)
                            .on_click(move |_, window, cx| toggle(window, cx))
                    }),
            );
        }
        div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(info)
            .child(actions)
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, email: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.revoking.as_ref()?;
        let lede = m::settings_forwarding_revoke_lede(email, &target.destination);
        let ack = cx.weak_entity();
        let go = cx.weak_entity();
        let close = cx.weak_entity();
        Some(
            ConfirmDialog::new(
                "forwarding-revoke",
                m::settings_forwarding_revoke_title(&target.label),
                if self.revoke_busy {
                    m::settings_forwarding_revoke_busy()
                } else {
                    m::settings_forwarding_turn_off()
                },
            )
            .open(true)
            .danger()
            .wide()
            .icon(IconName::TrashCan)
            .cancel_label(m::settings_forwarding_revoke_keep())
            .busy(self.revoke_busy)
            .disabled(!self.ack || self.revoke_busy)
            .error(self.revoke_error.clone())
            .theme(theme)
            .child(
                div()
                    .pb(px(10.0))
                    .child(Spans::new(&lede).text("forwarding-revoke-lede", &theme)),
            )
            .child(points(
                vec![
                    (
                        IconName::Ban,
                        m::settings_forwarding_revoke_point_new().to_owned(),
                    ),
                    (
                        IconName::Inbox,
                        m::settings_forwarding_revoke_point_kept(&target.label),
                    ),
                    (
                        IconName::LockKeyhole,
                        m::settings_forwarding_revoke_point_mailbox().to_owned(),
                    ),
                ],
                theme,
            ))
            .child(
                div().pt(px(12.0)).child(
                    Checkbox::new("forwarding-revoke-ack")
                        .checked(self.ack)
                        .label(m::settings_forwarding_revoke_ack())
                        .disabled(self.revoke_busy)
                        .theme(theme)
                        .on_change(move |mark: Mark, _, cx| {
                            let _ = ack.update(cx, |this, cx| {
                                this.ack = mark == Mark::On;
                                cx.notify();
                            });
                        }),
                ),
            )
            .on_confirm(move |_, cx| {
                let _ = go.update(cx, |this, cx| this.revoke(cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    if !this.revoke_busy {
                        this.revoking = None;
                        cx.notify();
                    }
                });
            })
            .into_any_element(),
        )
    }
}

impl Render for Forwarding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let Some(view) = current(cx, &self.ctx.account_id) else {
            return div().into_any_element();
        };
        let Some(row) = view.row(&self.address_id) else {
            return div().into_any_element();
        };
        let core = cx.global::<Services>().core().clone();
        let can_add = core
            .account()
            .billing(&self.ctx.account_id)
            .data()
            .is_some_and(|b| b.can_add_domains());
        let blocked = thelemail_core::addresses::model::setup_blocked_note(&row);
        let items = core
            .addresses()
            .forwarding(&self.ctx.account_id, &self.address_id);
        let failed = core
            .addresses()
            .forwarding_failed(&self.ctx.account_id, &self.address_id);
        let list = items.clone().unwrap_or_default();
        let live = list
            .iter()
            .filter(|d| d.state != ForwardingState::Revoked)
            .count();
        let email = row.email.clone();
        let this = cx.weak_entity();
        let launch_email = email.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(text(12.5, ColorToken::FgMuted, theme).child(Text::new(
                "forwarding-destinations".into(),
                m::settings_forwarding_destinations(live as u64).into(),
            )))
            .when(can_add, |el| {
                el.child(
                    Button::new("forwarding-add")
                        .tonal()
                        .size(Size::Sm)
                        .icon(IconName::Plus)
                        .label(m::settings_forwarding_add())
                        .disabled(blocked.is_some())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let email = launch_email.clone();
                            let _ =
                                this.update(cx, |this, cx| this.launch(email, None, window, cx));
                        }),
                )
            });
        let mut card = SettingsCard::new("address-forwarding")
            .title(m::settings_forwarding_title())
            .badge(header)
            .theme(theme)
            .child(
                text(13.0, ColorToken::FgMuted, theme)
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(Text::new(
                        "forwarding-lede".into(),
                        m::settings_forwarding_lede(&email).into(),
                    )),
            );
        if let Some(note) = blocked.clone() {
            card = card.child(
                div().px(px(12.0)).py(px(8.0)).child(
                    SettingsNote::new("forwarding-blocked", IconName::CircleInfo)
                        .theme(theme)
                        .child(Text::new("note".into(), note.into())),
                ),
            );
        }
        if let Some(line) = self.flash.clone() {
            card = card.child(flash(line, theme));
        }
        for d in &list {
            card = card.child(self.row(d, &email, blocked.is_some(), theme, cx));
        }
        if items.as_ref().is_some_and(Vec::is_empty) {
            card = card.child(
                div().p(px(12.0)).child(
                    EmptyState::new("forwarding-empty", m::settings_forwarding_empty())
                        .icon(IconName::ShareFromSquare)
                        .compact()
                        .theme(theme),
                ),
            );
        }
        if failed && items.is_none() {
            card = card.child(
                text(12.5, ColorToken::Danger700, theme)
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(Text::new(
                        "forwarding-failed".into(),
                        m::store_forwarding_load_failed().into(),
                    )),
            );
        }
        if !can_add {
            let upgrade = self.ctx.upgrade.clone();
            card = card.child(
                div().p(px(12.0)).child(
                    UpgradeNudge::new(
                        "forwarding-upgrade",
                        m::settings_forwarding_upgrade_title(),
                        m::settings_forwarding_upgrade_desc(),
                    )
                    .theme(theme)
                    .on_click(move |_, _, cx| upgrade(cx)),
                ),
            );
        }
        let dialog = self.dialog(theme, &email, cx);
        div().child(card).children(dialog).into_any_element()
    }
}
