use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement,
    SharedString, Styled, Text, Window, div,
};
use thelemail_core::account::Billing;
use thelemail_core::account::plans::{self, InviteMode};
use thelemail_core::api::billing::WorkspaceType;
use thelemail_core::api::workspaces::MemberRole;
use thelemail_core::members::rules::{self, Action, Rights};
use thelemail_core::members::{self, Membership};
use thelemail_i18n::m;
use thelemail_ui::avatar::{Avatar, initials, palette_slot};
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::{Align, DropdownMenu, MenuItem, Placement};
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::SettingsCard;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{Account, copy_link, custom_domains, seat_limit, usable_domains, web_origin};
use crate::router::SettingsSection;
use crate::services::Services;
use crate::settings::addresses::{mono, text};
use crate::settings::security::declined;
use crate::settings::task;

const DOT: f32 = 11.0;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Member { id: String, name: String },
    Invite { id: String, email: String },
}

impl Target {
    fn key(&self) -> String {
        match self {
            Self::Member { id, .. } => format!("m-{id}"),
            Self::Invite { id, .. } => format!("i-{id}"),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Member { name, .. } => name,
            Self::Invite { email, .. } => email,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Feedback {
    key: String,
    error: bool,
    text: SharedString,
    link: Option<String>,
}

struct Person<'a> {
    target: Target,
    name: &'a str,
    email: &'a str,
    role: &'a MemberRole,
    rights: Rights,
}

#[derive(Default)]
pub(super) struct Rows {
    busy: Option<String>,
    confirm: Option<(String, Action)>,
    feedback: Option<Feedback>,
}

fn role_label(role: &MemberRole) -> &'static str {
    match role {
        MemberRole::Owner => m::settings_member_role_owner(),
        MemberRole::Admin => m::settings_member_role_admin(),
        _ => m::settings_member_role_member(),
    }
}

fn role_pill(role: &MemberRole, theme: Theme) -> AnyElement {
    let (bg, fg) = match role {
        MemberRole::Owner => (ColorToken::Pine100, ColorToken::Pine700),
        MemberRole::Admin => (ColorToken::Brass100, ColorToken::Brass700),
        _ => (ColorToken::BgSunken, ColorToken::FgMuted),
    };
    text(11.0, fg, theme)
        .flex_none()
        .px(px(10.0))
        .py(px(3.0))
        .rounded_full()
        .bg(theme.color(bg))
        .font_weight(FontWeight::SEMIBOLD)
        .child(Text::new("role".into(), role_label(role).into()))
        .into_any_element()
}

fn seat_meter(used: u32, total: u32, theme: Theme) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(5.0))
        .children((0..total).map(|i| {
            let filled = i < used;
            div()
                .size(px(DOT))
                .rounded_full()
                .border(px(1.5))
                .border_color(theme.color(if filled {
                    ColorToken::Primary
                } else {
                    ColorToken::Pine500
                }))
                .when(filled, |el| el.bg(theme.color(ColorToken::Primary)))
        }))
        .into_any_element()
}

fn seat_note(line: impl Into<SharedString>, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(9.0))
        .child(
            div().flex_none().pt(px(2.0)).child(
                Icon::hidden(IconName::CircleInfo)
                    .size(15.0)
                    .color(theme.color(ColorToken::Brass600)),
            ),
        )
        .child(
            text(12.0, ColorToken::Brass700, theme)
                .flex_1()
                .child(Text::new("seat-note".into(), line.into())),
        )
        .into_any_element()
}

impl Account {
    fn act(&mut self, target: Target, action: Action, cx: &mut Context<Self>) {
        self.rows.feedback = None;
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let key = target.key();
        self.rows.busy = Some(key.clone());
        cx.notify();
        let origin = web_origin(cx);
        let work_target = target.clone();
        task::run(
            cx,
            async move {
                match (&work_target, action) {
                    (Target::Invite { id, .. }, Action::Revoke) => {
                        members::revoke(&core, &account_id, id).await.map(|()| None)
                    }
                    (Target::Invite { id, .. }, Action::Resend) => {
                        members::resend(&core, &account_id, id)
                            .await
                            .map(|issued| Some(rules::invite_link(&origin, &issued.token)))
                    }
                    (Target::Member { id, .. }, Action::Remove) => {
                        members::remove(&core, &account_id, id).await.map(|()| None)
                    }
                    (Target::Member { id, .. }, Action::Promote) => {
                        members::set_role(&core, &account_id, id, &MemberRole::Admin)
                            .await
                            .map(|()| None)
                    }
                    (Target::Member { id, .. }, Action::Demote) => {
                        members::set_role(&core, &account_id, id, &MemberRole::Member)
                            .await
                            .map(|()| None)
                    }
                    _ => Ok(None),
                }
            },
            move |this, result, cx| {
                if this.rows.busy.as_deref() == Some(key.as_str()) {
                    this.rows.busy = None;
                }
                match result {
                    Ok(link) => {
                        if this.rows.confirm.as_ref().is_some_and(|(k, _)| *k == key) {
                            this.rows.confirm = None;
                        }
                        if let Some(link) = link {
                            copy_link(&link, cx);
                            this.rows.feedback = Some(Feedback {
                                key,
                                error: false,
                                text: m::settings_member_link_copied().into(),
                                link: None,
                            });
                        }
                    }
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("members: {action:?} failed: {err:?}");
                        this.rows.feedback = Some(Feedback {
                            key,
                            error: true,
                            text: rules::action_error(&err, action, target.name()).into(),
                            link: None,
                        });
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn choose(
        &mut self,
        target: Target,
        action: Action,
        free_family: bool,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rows.feedback = None;
        match (&target, action) {
            (Target::Member { id, name }, Action::Remove) if free_family => {
                let (id, name) = (id.clone(), name.clone());
                self.ask_remove(id, name, email, window, cx);
            }
            (_, Action::Remove | Action::Revoke) => {
                self.rows.confirm = Some((target.key(), action));
                cx.notify();
            }
            _ => self.act(target, action, cx),
        }
    }

    fn menu(
        &self,
        target: &Target,
        rights: Rights,
        free_family: bool,
        email: &str,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.rows.busy.as_deref() == Some(target.key().as_str());
        let mut entries = Vec::new();
        let mut entry =
            |allowed: bool, label: &'static str, icon: IconName, action: Action, danger: bool| {
                if !allowed {
                    return;
                }
                let this = cx.weak_entity();
                let target = target.clone();
                let email = email.to_owned();
                let item = MenuItem::new(label)
                    .icon(icon)
                    .on_select(move |window, cx| {
                        let (target, email) = (target.clone(), email.clone());
                        let _ = this.update(cx, |this, cx| {
                            this.choose(target, action, free_family, email, window, cx)
                        });
                    });
                entries.push(if danger { item.danger() } else { item }.into());
            };
        entry(
            rights.resend,
            m::settings_member_resend(),
            IconName::Copy,
            Action::Resend,
            false,
        );
        entry(
            rights.promote,
            m::settings_member_make_admin(),
            IconName::ShieldCheck,
            Action::Promote,
            false,
        );
        entry(
            rights.demote,
            m::settings_member_make_member(),
            IconName::User,
            Action::Demote,
            false,
        );
        entry(
            rights.revoke,
            m::settings_member_revoke_invite(),
            IconName::TrashCan,
            Action::Revoke,
            true,
        );
        entry(
            rights.remove,
            m::settings_member_remove_from_workspace(),
            IconName::TrashCan,
            Action::Remove,
            true,
        );
        DropdownMenu::new(SharedString::from(format!("member-menu-{}", target.key())))
            .width(230.0)
            .placement(Placement::Bottom)
            .align(Align::End)
            .theme(theme)
            .entries(entries)
            .trigger(move |open, toggle, focus| {
                Button::new("member-menu-trigger")
                    .track_focus(&focus)
                    .variant(Variant::Ghost)
                    .size(Size::IconSm)
                    .icon(IconName::EllipsisVertical)
                    .accessibility_label(m::settings_member_actions())
                    .expanded(open)
                    .disabled(busy)
                    .theme(theme)
                    .on_click(move |_, window, cx| toggle(window, cx))
            })
            .into_any_element()
    }

    fn confirm_row(
        &self,
        target: &Target,
        action: Action,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.rows.busy.as_deref() == Some(target.key().as_str());
        let (line, label) = match (target, action) {
            (Target::Invite { email, .. }, _) => (
                m::settings_member_revoke_confirm(email),
                m::settings_member_revoke(),
            ),
            (Target::Member { name, .. }, _) => {
                (m::settings_member_remove_confirm(name), m::common_remove())
            }
        };
        let cancel = cx.weak_entity();
        let confirm = cx.weak_entity();
        let target = target.clone();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(
                text(12.5, ColorToken::Fg, theme).child(Text::new("confirm".into(), line.into())),
            )
            .child(
                Button::new("member-confirm-cancel")
                    .variant(Variant::Neutral)
                    .size(Size::Sm)
                    .label(m::common_cancel())
                    .disabled(busy)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = cancel.update(cx, |this, cx| {
                            this.rows.confirm = None;
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("member-confirm-go")
                    .variant(Variant::DangerSolid)
                    .size(Size::Sm)
                    .label(label)
                    .busy(busy)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let target = target.clone();
                        let _ = confirm.update(cx, |this, cx| this.act(target, action, cx));
                    }),
            )
            .into_any_element()
    }

    fn feedback(&self, feedback: &Feedback, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let (icon, tint) = if feedback.error {
            (IconName::CircleExclamation, ColorToken::Danger700)
        } else if feedback.link.is_some() {
            (IconName::CircleInfo, ColorToken::FgMuted)
        } else {
            (IconName::Check, ColorToken::Success700)
        };
        let dismiss = cx.weak_entity();
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .px(px(18.0))
            .pb(px(12.0))
            .pl(px(64.0))
            .child(
                div()
                    .flex_none()
                    .pt(px(2.0))
                    .child(Icon::hidden(icon).size(14.0).color(theme.color(tint))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        text(12.5, tint, theme)
                            .child(Text::new("feedback-text".into(), feedback.text.clone())),
                    )
                    .children(feedback.link.clone().map(|link| {
                        mono(11.5, ColorToken::FgMuted, theme)
                            .child(Text::new("feedback-link".into(), link.into()))
                    })),
            )
            .child(
                Button::new("member-feedback-dismiss")
                    .ghost()
                    .size(Size::IconXs)
                    .icon(IconName::Xmark)
                    .accessibility_label(m::settings_member_dismiss())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = dismiss.update(cx, |this, cx| {
                            this.rows.feedback = None;
                            cx.notify();
                        });
                    }),
            )
            .into_any_element()
    }

    fn person(
        &self,
        person: Person<'_>,
        free_family: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Person {
            target,
            name,
            email,
            role,
            rights,
        } = person;
        let pending = matches!(target, Target::Invite { .. });
        let key = target.key();
        let seed = match &target {
            Target::Member { id, .. } | Target::Invite { id, .. } => id.clone(),
        };
        let face = if pending {
            initials(None, Some(email))
        } else {
            initials(Some(name), Some(email))
        };
        let actions = rights.any().then(|| match &self.rows.confirm {
            Some((k, action)) if *k == key => self.confirm_row(&target, *action, theme, cx),
            _ => self.menu(&target, rights, free_family, email, theme, cx),
        });
        let feedback = self
            .rows
            .feedback
            .as_ref()
            .filter(|f| f.key == key)
            .cloned()
            .map(|f| self.feedback(&f, theme, cx));
        div()
            .id(SharedString::from(format!("member-{key}")))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(18.0))
                    .py(px(12.0))
                    .child(
                        Avatar::new(
                            SharedString::from(format!("member-avatar-{key}")),
                            face,
                            palette_slot(&seed),
                        )
                        .size(34.0)
                        .font(13.0)
                        .theme(theme),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .min_w_0()
                                    .child(
                                        text(13.5, ColorToken::FgStrong, theme)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .child(Text::new(
                                                "name".into(),
                                                name.to_owned().into(),
                                            )),
                                    )
                                    .when(pending, |el| {
                                        el.child(
                                            Badge::new(
                                                SharedString::from(format!("member-flag-{key}")),
                                                m::settings_member_invited(),
                                            )
                                            .tone(BadgeTone::Caution)
                                            .theme(theme),
                                        )
                                    }),
                            )
                            .child(
                                mono(11.5, ColorToken::FgMuted, theme)
                                    .child(Text::new("email".into(), email.to_owned().into())),
                            ),
                    )
                    .child(role_pill(role, theme))
                    .children(actions),
            )
            .children(feedback)
            .into_any_element()
    }

    pub(super) fn membership_card(
        &self,
        ws: &Membership,
        billing: Option<&Billing>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let caller = self.ctx.account_id.clone();
        let kind = &ws.workspace.kind;
        let code = billing.and_then(|b| b.plan_code.as_ref());
        let free_family = billing.is_some_and(Billing::is_free_family);
        let total = seat_limit(billing);
        let used = ws.seats_used();
        let pending = u64::try_from(ws.invites.len()).unwrap_or(0);
        let domains = custom_domains(cx, &caller);
        let usable = usable_domains(cx, &caller).len();
        let mode = plans::invite_mode(Some(kind), code);
        let manage = ws.can_manage(&caller);
        let room = rules::has_room(kind, used, total);
        let may_invite = ws.may_invite(&caller, mode, usable);
        let gated = rules::domain_gated(mode, room, usable);
        let full_note = plans::seats_full_note(Some(kind), total, code);
        let can_leave = ws.can_leave(&caller, free_family);

        let seat_bar = {
            let (usage, extra) = match total {
                Some(total) => {
                    let rich = if *kind == WorkspaceType::Business {
                        m::settings_member_seats_used_paid(used, u64::from(total))
                    } else if free_family {
                        m::settings_member_seats_used_free(used, u64::from(total))
                    } else {
                        m::settings_member_seats_used_included(used, u64::from(total))
                    };
                    (
                        rich,
                        (pending > 0).then(|| m::settings_member_pending_count(pending)),
                    )
                }
                None => (
                    m::settings_member_active_seats(u64::try_from(ws.members.len()).unwrap_or(0)),
                    (pending > 0).then(|| m::settings_member_invited_count(pending)),
                ),
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(12.0))
                .px(px(18.0))
                .py(px(13.0))
                .bg(theme.color(ColorToken::BgRaised))
                .children(total.map(|total| seat_meter(used.min(total), total, theme)))
                .child(
                    text(12.5, ColorToken::FgMuted, theme)
                        .flex()
                        .flex_wrap()
                        .child(div().child(Spans::new(&usage).text("seats-usage", &theme)))
                        .children(extra.map(|extra| {
                            div().child(Text::new(
                                "seats-extra".into(),
                                format!("\u{a0}· {extra}").into(),
                            ))
                        })),
                )
        };

        let mut people: Vec<AnyElement> = Vec::new();
        for member in &ws.members {
            let name = if member.full_name.trim().is_empty() {
                member.email.clone()
            } else {
                member.full_name.clone()
            };
            let rights = ws.member_rights(&caller, member);
            let target = Target::Member {
                id: member.account_id.clone(),
                name: name.clone(),
            };
            let person = Person {
                target,
                name: &name,
                email: &member.email,
                role: &member.role,
                rights,
            };
            people.push(self.person(person, free_family, theme, cx));
        }
        for invite in &ws.invites {
            let rights = ws.invite_rights(&caller, invite, &domains);
            let target = Target::Invite {
                id: invite.id.clone(),
                email: invite.email.clone(),
            };
            let person = Person {
                target,
                name: &invite.email,
                email: &invite.email,
                role: &invite.role,
                rights,
            };
            people.push(self.person(person, free_family, theme, cx));
        }

        let add_label = plans::add_member_label(Some(kind));
        let this = cx.weak_entity();
        let existing = mode == InviteMode::ExistingAccount;
        let add = |disabled: bool| {
            let this = this.clone();
            Button::new("members-add")
                .tonal()
                .size(Size::Sm)
                .icon(IconName::UserPlus)
                .label(add_label)
                .disabled(disabled)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.launch_invite(existing, window, cx));
                })
        };
        let note = |line: String| {
            text(11.5, ColorToken::FgFaint, theme).child(Text::new("foot-note".into(), line.into()))
        };
        let mut foot: Vec<AnyElement> = Vec::new();
        if may_invite && room {
            foot.push(add(false).into_any_element());
            let left = total.map(|t| t.saturating_sub(used));
            match (existing, total, left) {
                (true, Some(total), Some(left)) => foot.push(
                    note(m::settings_member_seats_free_existing(
                        left,
                        u64::from(total),
                        ws.hosted_display(),
                    ))
                    .into_any_element(),
                ),
                (false, Some(total), Some(left)) => {
                    if *kind == WorkspaceType::Business && used >= total {
                        foot.push(
                            note(m::settings_member_seats_prorated().to_owned()).into_any_element(),
                        );
                    } else if left > 0 {
                        foot.push(
                            note(m::settings_member_seats_available(left, u64::from(total)))
                                .into_any_element(),
                        );
                    }
                }
                _ => {}
            }
        } else if gated && manage {
            let open = self.ctx.open.clone();
            let has_domains = !domains.is_empty();
            foot.push(add(true).into_any_element());
            foot.push(seat_note(m::settings_member_domain_gate_manage(), theme));
            foot.push(
                Button::new("members-domains")
                    .tonal()
                    .size(Size::Sm)
                    .icon(IconName::Globe)
                    .label(if has_domains {
                        m::settings_member_finish_domain()
                    } else {
                        m::settings_member_add_domain()
                    })
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        open(
                            if has_domains {
                                SettingsSection::Domains
                            } else {
                                SettingsSection::NewDomain
                            },
                            cx,
                        )
                    })
                    .into_any_element(),
            );
        } else if gated {
            foot.push(seat_note(m::settings_member_domain_gate(), theme));
        } else if (!room || manage)
            && let Some(full) = full_note
        {
            foot.push(seat_note(full, theme));
        }
        if can_leave {
            let family = if ws.workspace.name.trim().is_empty() {
                m::settings_family_this_family().to_owned()
            } else {
                ws.workspace.name.clone()
            };
            let leave = cx.weak_entity();
            foot.push(
                Button::new("members-leave")
                    .ghost()
                    .size(Size::Sm)
                    .label(m::settings_family_leave())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        let family = family.clone();
                        let _ = leave.update(cx, |this, cx| this.ask_leave(family, window, cx));
                    })
                    .into_any_element(),
            );
        }

        let mut card = SettingsCard::new("members")
            .title(plans::membership_title(Some(kind)))
            .theme(theme);
        if !ws.workspace.name.trim().is_empty() {
            card = card.badge(
                Badge::new("members-name", ws.workspace.name.clone())
                    .tone(BadgeTone::Brand)
                    .theme(theme),
            );
        }
        card.child(seat_bar)
            .children(people)
            .when(!foot.is_empty(), |card| {
                card.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(14.0))
                        .px(px(18.0))
                        .py(px(14.0))
                        .children(foot),
                )
            })
            .into_any_element()
    }
}
