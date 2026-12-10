use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::addresses::delegates::{self, DelegationStatus};
use thelemail_core::api::delegations::SigningDelegation;
use thelemail_core::trust::format::key_id_hex;
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeStatus, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{Checkbox, Mark};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::field::TextField;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{SettingsCard, SettingsNote, UpgradeNudge};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::delegation_ceremony::DelegationCeremony;
use super::{Ctx, current, mono, text, watch};
use crate::services::Services;
use crate::settings::ceremony::Kind;
use crate::settings::security::{date_style, fmt_date};
use crate::settings::task;

pub(super) fn group_key_id(fingerprint: &str) -> String {
    let id = key_id_hex(fingerprint).to_uppercase();
    id.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn points(items: Vec<(IconName, String)>, theme: Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(items.into_iter().map(|(icon, line)| {
            div()
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(
                    div().pt(px(1.0)).child(
                        Icon::hidden(icon)
                            .size(16.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    ),
                )
                .child(text(13.0, ColorToken::Fg, theme).flex_1().child(Text::new(
                    ElementId::NamedChild(
                        ElementId::Name("point".into()).into(),
                        line.clone().into(),
                    ),
                    line.into(),
                )))
        }))
        .into_any_element()
}

pub(super) fn flash(line: SharedString, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .px(px(16.0))
        .py(px(10.0))
        .child(
            Icon::hidden(IconName::Check)
                .size(14.0)
                .color(theme.color(ColorToken::Success700)),
        )
        .child(text(12.5, ColorToken::Success700, theme).child(Text::new("flash".into(), line)))
        .into_any_element()
}

pub struct Delegations {
    ctx: Ctx,
    address_id: String,
    revoking: Option<SigningDelegation>,
    ack: bool,
    confirm: Entity<InputState>,
    busy: bool,
    error: Option<SharedString>,
    flash: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut App) -> Entity<Delegations> {
    cx.new(|cx| Delegations::new(ctx, address_id, window, cx))
}

impl Delegations {
    fn new(ctx: Ctx, address_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let confirm = cx.new(|cx| InputState::new(window, cx));
        let subscriptions = vec![
            watch(ctx.account_id.clone(), window, cx),
            cx.subscribe(&confirm, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            ctx,
            address_id,
            revoking: None,
            ack: false,
            confirm,
            busy: false,
            error: None,
            flash: None,
            _subscriptions: subscriptions,
        }
    }

    fn launch(&mut self, email: String, window: &mut Window, cx: &mut Context<Self>) {
        self.flash = None;
        let (account_id, address_id) = (self.ctx.account_id.clone(), self.address_id.clone());
        let view = cx.new(|cx| DelegationCeremony::new(account_id, address_id, email, window, cx));
        self.ctx
            .host
            .update(cx, |host, cx| host.launch(Kind::Delegation, view, cx));
    }

    fn open_revoke(&mut self, d: SigningDelegation, window: &mut Window, cx: &mut Context<Self>) {
        self.revoking = Some(d);
        self.ack = false;
        self.error = None;
        self.confirm
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    fn revoke(&mut self, email: String, cx: &mut Context<Self>) {
        let Some(target) = self.revoking.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (account_id, address_id) = (self.ctx.account_id.clone(), self.address_id.clone());
        let id = target.id.clone();
        task::run(
            cx,
            async move { delegates::revoke_signing(&core, &account_id, &address_id, &id).await },
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(_) => {
                        this.revoking = None;
                        this.flash =
                            Some(m::settings_delegation_revoked_done(&target.label, &email).into());
                    }
                    Err(err) => {
                        tracing::warn!("delegation revoke: {err}");
                        this.error = Some(super::delegation_ceremony::error_text(
                            &thelemail_core::addresses::delegates::DelegateError::Api(err),
                            m::settings_delegation_revoke_failed(),
                        ));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn row(
        &self,
        d: &SigningDelegation,
        status: DelegationStatus,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let style = date_style(&self.ctx.account_id, cx);
        let (badge, tone, when) = match status {
            DelegationStatus::Revoked => (
                m::settings_delegation_badge_revoked(),
                BadgeTone::Warning,
                m::settings_delegation_revoked_on(fmt_date(d.revoked_at.as_deref(), &style)),
            ),
            DelegationStatus::Expired => (
                m::settings_delegation_badge_expired(),
                BadgeTone::Neutral,
                m::settings_delegation_expired_on(fmt_date(Some(&d.not_after), &style)),
            ),
            DelegationStatus::Active => (
                m::settings_delegation_badge_active(),
                BadgeTone::Success,
                m::settings_delegation_expires_on(fmt_date(Some(&d.not_after), &style)),
            ),
        };
        let status_dot = match status {
            DelegationStatus::Revoked => BadgeStatus::Warning,
            DelegationStatus::Expired => BadgeStatus::Neutral,
            DelegationStatus::Active => BadgeStatus::Success,
        };
        let this = cx.weak_entity();
        let target = d.clone();
        div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .px(px(16.0))
            .py(px(12.0))
            .child(
                div()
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
                                    .child(Text::new(
                                        SharedString::from(format!("delegation-{}-label", d.id))
                                            .into(),
                                        d.label.clone().into(),
                                    )),
                            )
                            .child(
                                Badge::new(
                                    SharedString::from(format!("delegation-{}", d.id)),
                                    badge,
                                )
                                .tone(tone)
                                .status(status_dot)
                                .theme(theme),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(mono(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                SharedString::from(format!("delegation-{}-key", d.id)).into(),
                                group_key_id(&d.signer_fingerprint).into(),
                            )))
                            .child(text(12.0, ColorToken::FgMuted, theme).child(Text::new(
                                SharedString::from(format!("delegation-{}-when", d.id)).into(),
                                when.into(),
                            ))),
                    ),
            )
            .when(status == DelegationStatus::Active, |el| {
                el.child(
                    Button::new(SharedString::from(format!("delegation-revoke-{}", d.id)))
                        .variant(Variant::Ghost)
                        .size(Size::Sm)
                        .label(m::settings_delegation_revoke())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let target = target.clone();
                            let _ =
                                this.update(cx, |this, cx| this.open_revoke(target, window, cx));
                        }),
                )
            })
            .into_any_element()
    }

    fn dialog(&self, theme: Theme, email: String, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.revoking.as_ref()?;
        let typed = self.confirm.read(cx).value().trim().to_lowercase();
        let ready = self.ack && typed == target.label.to_lowercase() && !self.busy;
        let lede = m::settings_delegation_revoke_lede(&target.label, &target.address);
        let confirm_line = m::settings_delegation_revoke_confirm(&target.label);
        let ack = cx.weak_entity();
        let go = cx.weak_entity();
        let close = cx.weak_entity();
        Some(
            ConfirmDialog::new(
                "delegation-revoke",
                m::settings_delegation_revoke_title(&target.label),
                if self.busy {
                    m::settings_delegation_revoking()
                } else {
                    m::settings_delegation_revoke()
                },
            )
            .open(true)
            .danger()
            .wide()
            .icon(IconName::TrashCan)
            .cancel_label(m::settings_delegation_revoke_keep())
            .busy(self.busy)
            .disabled(!ready)
            .error(self.error.clone())
            .theme(theme)
            .child(
                div()
                    .pb(px(10.0))
                    .child(Spans::new(&lede).text("delegation-revoke-lede", &theme)),
            )
            .child(points(
                vec![
                    (
                        IconName::ShieldSlash,
                        m::settings_delegation_revoke_point_stop().to_owned(),
                    ),
                    (
                        IconName::Clock,
                        m::settings_delegation_revoke_point_outside().to_owned(),
                    ),
                    (
                        IconName::Ban,
                        m::settings_delegation_revoke_point_untouched().to_owned(),
                    ),
                ],
                theme,
            ))
            .child(
                div().pt(px(12.0)).child(
                    Checkbox::new("delegation-revoke-ack")
                        .checked(self.ack)
                        .label(m::settings_delegation_revoke_ack(&target.address))
                        .disabled(self.busy)
                        .theme(theme)
                        .on_change(move |mark: Mark, _, cx| {
                            let _ = ack.update(cx, |this, cx| {
                                this.ack = mark == Mark::On;
                                cx.notify();
                            });
                        }),
                ),
            )
            .child(
                div()
                    .pt(px(12.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().child(Spans::new(&confirm_line).styled(&theme)))
                    .child(
                        TextField::new("delegation-revoke-confirm", &self.confirm)
                            .label(confirm_line.plain())
                            .disabled(self.busy)
                            .theme(theme),
                    ),
            )
            .on_confirm(move |_, cx| {
                let email = email.clone();
                let _ = go.update(cx, |this, cx| this.revoke(email, cx));
            })
            .on_close(move |_, cx| {
                let _ = close.update(cx, |this, cx| {
                    if !this.busy {
                        this.revoking = None;
                        cx.notify();
                    }
                });
            })
            .into_any_element(),
        )
    }
}

impl Render for Delegations {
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
            .signing(&self.ctx.account_id, &self.address_id);
        let failed = core
            .addresses()
            .signing_failed(&self.ctx.account_id, &self.address_id);
        let now = jiff::Timestamp::now().as_millisecond();
        let rows: Vec<(SigningDelegation, DelegationStatus)> = items
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|d| {
                let status =
                    delegates::delegation_status(d.revoked_at.as_deref(), &d.not_after, now);
                (d, status)
            })
            .collect();
        let active = rows
            .iter()
            .filter(|(_, s)| *s == DelegationStatus::Active)
            .count();
        let email = row.email.clone();
        let this = cx.weak_entity();
        let launch_email = email.clone();
        let header = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(text(12.5, ColorToken::FgMuted, theme).child(Text::new(
                "delegation-active-count".into(),
                m::settings_delegation_active_count(active as u64).into(),
            )))
            .when(can_add, |el| {
                el.child(
                    Button::new("delegation-authorize")
                        .tonal()
                        .size(Size::Sm)
                        .icon(IconName::Plus)
                        .label(m::settings_delegation_authorize())
                        .disabled(blocked.is_some())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let email = launch_email.clone();
                            let _ = this.update(cx, |this, cx| this.launch(email, window, cx));
                        }),
                )
            });
        let mut card = SettingsCard::new("address-delegations")
            .title(m::settings_delegation_title())
            .badge(header)
            .theme(theme)
            .child(
                text(13.0, ColorToken::FgMuted, theme)
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(Text::new(
                        "delegation-lede".into(),
                        m::settings_delegation_card_lede(&email).into(),
                    )),
            );
        if let Some(note) = blocked.clone() {
            card = card.child(
                div().px(px(12.0)).py(px(8.0)).child(
                    SettingsNote::new("delegation-blocked", IconName::CircleInfo)
                        .theme(theme)
                        .child(Text::new("note".into(), note.into())),
                ),
            );
        }
        if let Some(line) = self.flash.clone() {
            card = card.child(flash(line, theme));
        }
        for (d, status) in &rows {
            card = card.child(self.row(d, *status, theme, cx));
        }
        if items.as_ref().is_some_and(Vec::is_empty) {
            card = card.child(
                div().p(px(12.0)).child(
                    EmptyState::new("delegation-empty", m::settings_delegation_empty())
                        .icon(IconName::UserPen)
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
                        "delegation-failed".into(),
                        m::store_delegations_load_failed().into(),
                    )),
            );
        }
        if !can_add {
            let upgrade = self.ctx.upgrade.clone();
            card = card.child(
                div().p(px(12.0)).child(
                    UpgradeNudge::new(
                        "delegation-upgrade",
                        m::settings_delegation_upgrade_title(),
                        m::settings_delegation_upgrade_desc(),
                    )
                    .theme(theme)
                    .on_click(move |_, _, cx| upgrade(cx)),
                ),
            );
        }
        let dialog = self.dialog(theme, email, cx);
        div().child(card).children(dialog).into_any_element()
    }
}
