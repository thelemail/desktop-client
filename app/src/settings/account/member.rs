use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Text, Window, div,
};
use thelemail_core::CoreEvent;
use thelemail_core::addresses::model::is_valid_local_part;
use thelemail_core::api::workspaces::{DomainInvite, MemberRole};
use thelemail_core::members::{self, rules};
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, Select, SelectChanged, SelectOption, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{
    InviteLink, billing, callout, copy_link, invite_link_box, membership, reminder, seat_limit,
    usable_domains, web_origin,
};
use crate::bridge::{Hub, HubEvent};
use crate::services::Services;
use crate::settings::addresses::{mono, text};
use crate::settings::ceremony::{CeremonyEvent, done_screen, pane, shell};
use crate::settings::security::declined;
use crate::settings::task;

const ADMIN: &str = "admin";
const MEMBER: &str = "member";

struct Sent {
    address: String,
    link: String,
    delivered_to: Option<String>,
    role: MemberRole,
}

pub struct AddMember {
    account_id: String,
    business: bool,
    local: Entity<InputState>,
    email: Entity<InputState>,
    domain: Entity<Select>,
    role: Entity<Select>,
    picked_domain: Option<String>,
    admin: bool,
    submitting: bool,
    error: Option<SharedString>,
    sent: Option<Sent>,
    copied: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for AddMember {}

impl AddMember {
    pub fn new(
        account_id: String,
        business: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let local = cx.new(|cx| {
            InputState::new(window, cx).placeholder(if business { "camille" } else { "jules" })
        });
        let email = cx.new(|cx| {
            InputState::new(window, cx).placeholder(m::settings_ceremony_member_email_placeholder())
        });
        let domain = cx.new(|cx| {
            Select::new("member-domain", Vec::new(), cx).label(m::settings_ceremony_domain_aria())
        });
        let role = cx.new(|cx| {
            let mut select = Select::new(
                "member-role",
                vec![
                    SelectOption::new(MEMBER, m::settings_ceremony_member_role_member()),
                    SelectOption::new(ADMIN, m::settings_ceremony_member_role_admin()),
                ],
                cx,
            )
            .label(m::settings_ceremony_member_role_label());
            select.set_selected_value(MEMBER, cx);
            select
        });
        let redraw =
            |_: &mut Self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            };
        let hub = cx.global::<Hub>().0.clone();
        let watched = account_id.clone();
        let subscriptions = vec![
            cx.subscribe(&local, redraw),
            cx.subscribe(&email, redraw),
            cx.subscribe(&domain, |this, _, event: &SelectChanged, cx| {
                this.picked_domain = Some(event.value.to_string());
                cx.notify();
            }),
            cx.subscribe(&role, |this, _, event: &SelectChanged, cx| {
                this.admin = event.value.as_ref() == ADMIN;
                cx.notify();
            }),
            cx.subscribe(&hub, move |this, _, event, cx| match event {
                HubEvent::Core(
                    CoreEvent::DomainsChanged { account_id }
                    | CoreEvent::MembersChanged { account_id }
                    | CoreEvent::BillingChanged { account_id },
                ) if *account_id == watched => {
                    this.sync_domains(cx);
                    cx.notify();
                }
                _ => {}
            }),
        ];
        let mut this = Self {
            account_id,
            business,
            local,
            email,
            domain,
            role,
            picked_domain: None,
            admin: false,
            submitting: false,
            error: None,
            sent: None,
            copied: false,
            _subscriptions: subscriptions,
        };
        this.sync_domains(cx);
        this
    }

    fn sync_domains(&mut self, cx: &mut Context<Self>) {
        let domains = usable_domains(cx, &self.account_id);
        let keep = self
            .picked_domain
            .as_ref()
            .filter(|id| domains.iter().any(|d| d.id == **id))
            .cloned();
        let selected = keep.or_else(|| domains.first().map(|d| d.id.clone()));
        let options = domains
            .iter()
            .map(|d| SelectOption::new(d.id.clone(), d.domain.clone()))
            .collect();
        self.picked_domain = selected.clone();
        self.domain.update(cx, |select, cx| {
            select.set_options(options, cx);
            if let Some(id) = &selected {
                select.set_selected_value(id, cx);
            }
        });
    }

    fn domain_name(&self, cx: &Context<Self>) -> Option<String> {
        let id = self.picked_domain.as_ref()?;
        usable_domains(cx, &self.account_id)
            .into_iter()
            .find(|d| d.id == *id)
            .map(|d| d.domain)
    }

    fn local_part(&self, cx: &Context<Self>) -> String {
        self.local.read(cx).value().trim().to_lowercase()
    }

    fn delivery(&self, cx: &Context<Self>) -> String {
        self.email.read(cx).value().trim().to_owned()
    }

    fn conflict(&self, cx: &Context<Self>) -> bool {
        let local = self.local_part(cx);
        let Some(domain) = self.domain_name(cx) else {
            return false;
        };
        !local.is_empty()
            && membership(cx, &self.account_id)
                .data()
                .is_some_and(|ws| ws.taken(&format!("{local}@{domain}")))
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        let delivery = self.delivery(cx);
        !self.submitting
            && self.domain_name(cx).is_some()
            && is_valid_local_part(&self.local_part(cx))
            && (delivery.is_empty() || rules::plausible_delivery(&delivery))
            && !self.conflict(cx)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        cx.emit(if self.sent.is_some() {
            CeremonyEvent::Completed
        } else {
            CeremonyEvent::Closed
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some(domain_id) = self.picked_domain.clone() else {
            return;
        };
        self.submitting = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let local = self.local_part(cx);
        let delivery = self.delivery(cx);
        let role = if self.business && self.admin {
            MemberRole::Admin
        } else {
            MemberRole::Member
        };
        let origin = web_origin(cx);
        task::run(
            cx,
            async move {
                let input = DomainInvite {
                    custom_domain_id: &domain_id,
                    local_part: &local,
                    role: &role,
                    deliver_to: (!delivery.is_empty()).then_some(delivery.as_str()),
                };
                members::invite(&core, &account_id, &input)
                    .await
                    .map(|issued| Sent {
                        link: rules::invite_link(&origin, &issued.token),
                        address: issued.invite.email,
                        delivered_to: issued.invite.deliver_to,
                        role: issued.invite.role,
                    })
            },
            |this, result, cx| {
                this.submitting = false;
                match result {
                    Ok(sent) => this.sent = Some(sent),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("members: invite failed: {err:?}");
                        this.error = Some(rules::invite_error(&err).into());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(sent) = &self.sent {
            copy_link(&sent.link, cx);
            self.copied = true;
            cx.notify();
        }
    }

    fn form(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let domains = usable_domains(cx, &self.account_id);
        let local = self.local_part(cx);
        let raw_local = self.local.read(cx).value().to_string();
        let delivery = self.delivery(cx);
        let address_problem: Option<&'static str> = if domains.is_empty() {
            Some(m::settings_ceremony_member_no_domain())
        } else if !raw_local.is_empty() && !is_valid_local_part(&local) {
            Some(m::settings_local_part_invalid())
        } else if self.conflict(cx) {
            Some(m::settings_ceremony_member_address_conflict())
        } else {
            None
        };
        let domain_control: AnyElement = match domains.len() {
            0 => mono(14.0, ColorToken::FgMuted, theme)
                .child("—")
                .into_any_element(),
            1 => mono(14.0, ColorToken::FgStrong, theme)
                .child(Text::new("domain".into(), domains[0].domain.clone().into()))
                .into_any_element(),
            _ => div()
                .w(px(200.0))
                .child(self.domain.clone())
                .into_any_element(),
        };
        let ws = membership(cx, &self.account_id).data().cloned();
        let billing = billing(cx, &self.account_id);
        let total = seat_limit(billing.as_ref());
        let used = ws.as_ref().map_or(0, |ws| ws.seats_used());
        let left = total.map(|t| i64::from(t) - i64::from(used));
        let seats = if self.business {
            callout(
                "seats",
                IconName::Receipt,
                false,
                m::settings_ceremony_member_seat_adds_org(),
                format!(
                    "{} {}",
                    if left.unwrap_or(0) > 0 {
                        m::settings_ceremony_member_seat_paid_org()
                    } else {
                        m::settings_ceremony_member_seat_prorated_org()
                    },
                    m::settings_ceremony_member_seat_remove_org()
                ),
                theme,
            )
        } else {
            let remain = left.unwrap_or(0) - 1;
            callout(
                "seats",
                IconName::Team,
                true,
                m::settings_ceremony_member_seat_uses_family(
                    total.map(|t| t.to_string()).unwrap_or_default(),
                ),
                if remain >= 0 {
                    m::settings_ceremony_member_seat_remain_family(remain.unsigned_abs())
                } else {
                    m::settings_ceremony_member_seat_none_remain_family().to_owned()
                },
                theme,
            )
        };
        let delivery_bad = !delivery.is_empty() && !rules::plausible_delivery(&delivery);
        let role_hint = if self.admin {
            m::settings_ceremony_member_role_admin_hint()
        } else {
            m::settings_ceremony_member_role_member_hint()
        };
        pane()
            .id("member-form")
            .child(
                text(13.5, ColorToken::Fg, theme).child(Text::new(
                    "lede".into(),
                    if self.business {
                        m::settings_ceremony_member_lede_org()
                    } else {
                        m::settings_ceremony_member_lede_family()
                    }
                    .into(),
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        FieldLabel::new(m::settings_ceremony_member_address_label()).theme(theme),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    TextField::new("member-local", &self.local)
                                        .mono()
                                        .invalid(address_problem.is_some() && !domains.is_empty())
                                        .disabled(domains.is_empty() || self.submitting)
                                        .label(m::settings_ceremony_member_address_label())
                                        .theme(theme),
                                ),
                            )
                            .child(text(14.0, ColorToken::FgMuted, theme).child("@"))
                            .child(domain_control),
                    )
                    .child(
                        Status::new("member-address-status")
                            .tone(Tone::Bad)
                            .text(address_problem.unwrap_or_default())
                            .theme(theme),
                    ),
            )
            .when(self.business, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            FieldLabel::new(m::settings_ceremony_member_role_label()).theme(theme),
                        )
                        .child(div().w(px(220.0)).child(self.role.clone()))
                        .child(
                            Status::new("member-role-hint")
                                .tone(Tone::Hint)
                                .text(role_hint)
                                .theme(theme),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        FieldLabel::new(m::settings_ceremony_member_send_to_label())
                            .aux(
                                text(12.0, ColorToken::FgFaint, theme)
                                    .child(m::settings_ceremony_member_optional()),
                            )
                            .theme(theme),
                    )
                    .child(
                        TextField::new("member-email", &self.email)
                            .mono()
                            .invalid(delivery_bad)
                            .disabled(self.submitting)
                            .label(m::settings_ceremony_member_send_to_label())
                            .theme(theme),
                    )
                    .child(
                        Status::new("member-email-status")
                            .tone(if delivery_bad { Tone::Bad } else { Tone::Hint })
                            .text(if delivery_bad {
                                m::settings_ceremony_member_email_invalid()
                            } else {
                                m::settings_ceremony_member_email_hint()
                            })
                            .theme(theme),
                    ),
            )
            .child(
                Status::new("member-error")
                    .tone(Tone::Bad)
                    .text(self.error.clone().unwrap_or_default())
                    .theme(theme),
            )
            .child(seats)
            .into_any_element()
    }

    fn done(&self, sent: &Sent, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let copy = cx.weak_entity();
        let used = membership(cx, &self.account_id)
            .data()
            .map_or(0, |ws| ws.seats_used());
        let role = match sent.role {
            MemberRole::Admin => m::settings_ceremony_member_role_admin(),
            _ => m::settings_ceremony_member_role_member(),
        };
        let delivered: AnyElement = match &sent.delivered_to {
            Some(email) => div()
                .child(
                    Spans::new(&m::settings_ceremony_member_emailed_to(email))
                        .text("delivered", &theme),
                )
                .into_any_element(),
            None => div()
                .child(Text::new(
                    "delivered".into(),
                    m::settings_ceremony_member_share_link().into(),
                ))
                .into_any_element(),
        };
        done_screen(
            IconName::ConfirmPerson,
            m::settings_ceremony_member_done_title(),
            m::settings_ceremony_member_done_desc(&sent.address),
            theme,
        )
        .id("member-done-pane")
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_center()
                .gap(px(9.0))
                .px(px(14.0))
                .py(px(9.0))
                .face(
                    Face::new(theme.color(ColorToken::Pine100))
                        .edge(theme.color(ColorToken::Pine500)),
                )
                .child(
                    mono(12.5, ColorToken::Pine700, theme)
                        .child(Text::new("address".into(), sent.address.clone().into())),
                )
                .when(self.business, |el| {
                    el.child(
                        Badge::new("member-done-role", role)
                            .tone(BadgeTone::Brand)
                            .theme(theme),
                    )
                }),
        )
        .child(invite_link_box(
            InviteLink {
                id: "member-copy-link",
                label: m::settings_ceremony_member_link_label(),
                note: m::settings_ceremony_member_link_expiry(),
                link: &sent.link,
                copy: m::settings_ceremony_member_copy_link(),
                copied: self.copied,
            },
            theme,
            move |_, cx| {
                let _ = copy.update(cx, |this, cx| this.copy(cx));
            },
        ))
        .child(reminder(
            Some(if sent.delivered_to.is_some() {
                IconName::MailCheck
            } else {
                IconName::Sent
            }),
            delivered,
            theme,
        ))
        .when(self.business, |el| {
            el.child(reminder(
                Some(IconName::Receipt),
                div()
                    .child(Text::new(
                        "count".into(),
                        m::settings_ceremony_member_count(u64::from(used)).into(),
                    ))
                    .font_weight(FontWeight::MEDIUM)
                    .into_any_element(),
                theme,
            ))
        })
        .into_any_element()
    }
}

impl Render for AddMember {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let step = usize::from(self.sent.is_some());
        let steps = vec![
            m::settings_ceremony_member_step_person(),
            if self.business {
                m::settings_ceremony_member_step_seat_invite()
            } else {
                m::settings_ceremony_member_step_invite()
            },
        ];
        let close = cx.weak_entity();
        let dialog = shell(
            "member-ceremony",
            if self.business {
                IconName::Company
            } else {
                IconName::AddPerson
            },
            if self.business {
                m::settings_ceremony_member_eyebrow_org()
            } else {
                m::settings_ceremony_member_eyebrow_family()
            },
            if self.business {
                m::settings_ceremony_member_title_org()
            } else {
                m::settings_ceremony_member_title_family()
            },
            Some((steps, step)),
            theme,
        )
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        let this = cx.weak_entity();
        if let Some(sent) = self.sent.take() {
            let body = self.done(&sent, theme, cx);
            self.sent = Some(sent);
            return dialog.child(body).footer(
                Button::new("member-done")
                    .primary()
                    .label(m::common_done())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.close(cx));
                    }),
            );
        }
        let ready = self.ready(cx);
        let cancel = this.clone();
        dialog
            .child(self.form(theme, cx))
            .footer(
                Button::new("member-cancel")
                    .variant(Variant::Neutral)
                    .label(m::common_cancel())
                    .disabled(self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = cancel.update(cx, |this, cx| this.close(cx));
                    }),
            )
            .footer(
                Button::new("member-submit")
                    .primary()
                    .label(m::settings_ceremony_member_submit())
                    .trailing(IconName::Right)
                    .busy(self.submitting)
                    .busy_label(m::settings_ceremony_member_creating())
                    .disabled(!ready && !self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.submit(cx));
                    }),
            )
    }
}
