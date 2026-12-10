use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::account::plans::format_bytes;
use thelemail_core::api::billing::{Plan, PlanCode};
use thelemail_core::members::{self, rules};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Variant};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldLabel, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::{
    InviteLink, billing, callout, copy_link, invite_link_box, membership, reminder, seat_limit,
    web_origin,
};
use crate::services::Services;
use crate::settings::addresses::text;
use crate::settings::ceremony::{CeremonyEvent, done_screen, pane, shell};
use crate::settings::security::declined;
use crate::settings::task;

const NAME_MAX: usize = 120;

fn redraw<T: 'static>(_: &mut T, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<T>) {
    if matches!(event, InputEvent::Change) {
        cx.notify();
    }
}

struct Invited {
    email: String,
    link: String,
}

pub struct FamilyInvite {
    account_id: String,
    own_email: String,
    email: Entity<InputState>,
    submitting: bool,
    error: Option<SharedString>,
    invited: Option<Invited>,
    copied: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for FamilyInvite {}

impl FamilyInvite {
    pub fn new(
        account_id: String,
        own_email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let domain = membership(cx, &account_id)
            .data()
            .map(|ws| ws.default_domain.clone())
            .unwrap_or_default();
        let email = cx.new(|cx| InputState::new(window, cx).placeholder(format!("jules@{domain}")));
        let subscriptions = vec![cx.subscribe(&email, redraw)];
        Self {
            account_id,
            own_email,
            email,
            submitting: false,
            error: None,
            invited: None,
            copied: false,
            _subscriptions: subscriptions,
        }
    }

    fn value(&self, cx: &Context<Self>) -> String {
        self.email.read(cx).value().trim().to_lowercase()
    }

    fn problem(&self, cx: &Context<Self>) -> Option<String> {
        let value = self.value(cx);
        membership(cx, &self.account_id)
            .data()
            .and_then(|ws| ws.family_invite_problem(&value, &self.own_email))
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        !self.submitting && !self.value(cx).is_empty() && self.problem(cx).is_none()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        cx.emit(if self.invited.is_some() {
            CeremonyEvent::Completed
        } else {
            CeremonyEvent::Closed
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        self.submitting = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let email = self.value(cx);
        let origin = web_origin(cx);
        let seats = seat_limit(billing(cx, &self.account_id).as_ref());
        let hosted = membership(cx, &self.account_id)
            .data()
            .map(|ws| ws.hosted_display())
            .unwrap_or_default();
        task::run(
            cx,
            async move {
                members::invite_to_family(&core, &account_id, &email)
                    .await
                    .map(|issued| Invited {
                        email: issued.invite.email,
                        link: rules::invite_link(&origin, &issued.token),
                    })
                    .map_err(|err| (err, email))
            },
            move |this, result, cx| {
                this.submitting = false;
                match result {
                    Ok(invited) => this.invited = Some(invited),
                    Err((err, _)) if declined(&err) => {}
                    Err((err, email)) => {
                        tracing::warn!("members: family invite failed: {err:?}");
                        this.error =
                            Some(rules::family_invite_error(&err, &email, seats, &hosted).into());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(invited) = &self.invited {
            copy_link(&invited.link, cx);
            self.copied = true;
            cx.notify();
        }
    }

    fn form(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let ws = membership(cx, &self.account_id).data().cloned();
        let hosted = ws
            .as_ref()
            .map(|ws| ws.hosted_display())
            .unwrap_or_default();
        let total = seat_limit(billing(cx, &self.account_id).as_ref());
        let used = ws.as_ref().map_or(0, |ws| ws.seats_used());
        let problem = self.problem(cx);
        let seats = total.map(|total| {
            let remain = i64::from(total) - i64::from(used) - 1;
            let note = format!(
                "{} {}",
                if remain >= 0 {
                    m::settings_ceremony_family_invite_seat_remain(remain.unsigned_abs())
                } else {
                    m::settings_ceremony_family_invite_seat_none_remain().to_owned()
                },
                m::settings_ceremony_family_invite_not_charged()
            );
            callout(
                "seats",
                IconName::Users,
                true,
                m::settings_ceremony_family_invite_seat_uses(total.to_string()),
                note,
                theme,
            )
        });
        pane()
            .id("family-invite-form")
            .child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_ceremony_family_invite_lede().into(),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        FieldLabel::new(m::settings_ceremony_family_invite_email_label())
                            .theme(theme),
                    )
                    .child(
                        TextField::new("family-invite-email", &self.email)
                            .mono()
                            .invalid(problem.is_some())
                            .disabled(self.submitting)
                            .label(m::settings_ceremony_family_invite_email_label())
                            .theme(theme),
                    )
                    .child(
                        Status::new("family-invite-status")
                            .tone(if problem.is_some() {
                                Tone::Bad
                            } else {
                                Tone::Hint
                            })
                            .text(problem.unwrap_or_else(|| {
                                m::settings_ceremony_family_invite_email_hint(&hosted)
                            }))
                            .theme(theme),
                    ),
            )
            .child(
                Status::new("family-invite-error")
                    .tone(Tone::Bad)
                    .text(self.error.clone().unwrap_or_default())
                    .theme(theme),
            )
            .children(seats)
            .into_any_element()
    }

    fn done(&self, invited: &Invited, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let copy = cx.weak_entity();
        done_screen(
            IconName::UserCheck,
            m::settings_ceremony_family_invite_done_title(),
            m::settings_ceremony_family_invite_done_desc(&invited.email),
            theme,
        )
        .id("family-invite-done-pane")
        .child(invite_link_box(
            InviteLink {
                id: "family-copy-link",
                label: m::settings_ceremony_family_invite_link_label(),
                note: m::settings_ceremony_family_invite_link_expiry(),
                link: &invited.link,
                copy: m::settings_ceremony_family_invite_copy_link(),
                copied: self.copied,
            },
            theme,
            move |_, cx| {
                let _ = copy.update(cx, |this, cx| this.copy(cx));
            },
        ))
        .child(reminder(
            Some(IconName::EnvelopeCircleCheck),
            div()
                .child(
                    Spans::new(&m::settings_ceremony_family_invite_also_sent(
                        &invited.email,
                    ))
                    .text("also-sent", &theme),
                )
                .into_any_element(),
            theme,
        ))
        .child(reminder(
            None,
            div()
                .child(Text::new(
                    "nothing-changes".into(),
                    m::settings_ceremony_family_invite_nothing_changes().into(),
                ))
                .into_any_element(),
            theme,
        ))
        .into_any_element()
    }
}

impl Render for FamilyInvite {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let family = membership(cx, &self.account_id)
            .data()
            .map(|ws| ws.workspace.name.clone())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| m::settings_ceremony_family_invite_family_fallback().to_owned());
        let step = usize::from(self.invited.is_some());
        let close = cx.weak_entity();
        let dialog = shell(
            "family-invite-ceremony",
            IconName::UserPlus,
            m::settings_ceremony_family_eyebrow(),
            m::settings_ceremony_family_invite_title(&family),
            Some((
                vec![
                    m::settings_ceremony_family_invite_step_person(),
                    m::settings_ceremony_family_invite_step_invite(),
                ],
                step,
            )),
            theme,
        )
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        });
        let this = cx.weak_entity();
        if let Some(invited) = self.invited.take() {
            let body = self.done(&invited, theme, cx);
            self.invited = Some(invited);
            return dialog.child(body).footer(
                Button::new("family-invite-done")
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
                Button::new("family-invite-cancel")
                    .variant(Variant::Neutral)
                    .label(m::common_cancel())
                    .disabled(self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = cancel.update(cx, |this, cx| this.close(cx));
                    }),
            )
            .footer(
                Button::new("family-invite-submit")
                    .primary()
                    .label(m::settings_ceremony_family_invite_submit())
                    .trailing(IconName::ArrowRight)
                    .busy(self.submitting)
                    .busy_label(m::settings_ceremony_family_invite_sending())
                    .disabled(!ready && !self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.submit(cx));
                    }),
            )
    }
}

pub struct FamilyStart {
    account_id: String,
    name: Entity<InputState>,
    busy: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<CeremonyEvent> for FamilyStart {}

fn free_family(cx: &Context<FamilyStart>) -> Option<Plan> {
    cx.global::<Services>()
        .core()
        .account()
        .catalog()
        .data()
        .and_then(|c| c.plan(&PlanCode::FreeFamily).cloned())
}

impl FamilyStart {
    pub fn new(account_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let first = cx
            .global::<Services>()
            .core()
            .account()
            .profile(&account_id)
            .data()
            .and_then(|me| me.full_name.split_whitespace().next().map(str::to_owned));
        let suggested = match first {
            Some(first) => m::settings_ceremony_family_start_default_name(first),
            None => m::settings_ceremony_family_start_default_name_fallback().to_owned(),
        };
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(suggested, window, cx);
            state
        });
        let subscriptions = vec![cx.subscribe(&name, redraw)];
        Self {
            account_id,
            name,
            busy: false,
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn value(&self, cx: &Context<Self>) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn ready(&self, cx: &Context<Self>) -> bool {
        let name = self.value(cx);
        !self.busy && !name.is_empty() && name.chars().count() <= NAME_MAX
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(CeremonyEvent::Closed);
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.account_id.clone();
        let name = self.value(cx);
        task::run(
            cx,
            async move { members::start_family(&core, &account_id, &name).await },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(CeremonyEvent::Completed),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("members: starting a family failed: {err:?}");
                        this.error = Some(
                            rules::workspace_error(&err, || {
                                m::settings_ceremony_family_start_error().to_owned()
                            })
                            .into(),
                        );
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }
}

impl Render for FamilyStart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let plan = free_family(cx);
        let seats = plan.as_ref().and_then(|p| p.max_seats);
        let close = cx.weak_entity();
        let mut body = pane().id("family-start-form");
        if let Some(seats) = seats {
            body = body.child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_ceremony_family_start_lede(seats).into(),
            )));
        }
        body = body
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        FieldLabel::new(m::settings_ceremony_family_start_name_label())
                            .theme(theme),
                    )
                    .child(
                        TextField::new("family-start-name", &self.name)
                            .disabled(self.busy)
                            .label(m::settings_ceremony_family_start_name_label())
                            .theme(theme),
                    )
                    .child(
                        Status::new("family-start-hint")
                            .tone(Tone::Hint)
                            .text(m::settings_ceremony_family_start_name_hint())
                            .theme(theme),
                    ),
            )
            .child(
                Status::new("family-start-error")
                    .tone(Tone::Bad)
                    .text(self.error.clone().unwrap_or_default())
                    .theme(theme),
            );
        if let (Some(seats), Some(plan)) = (seats, plan.as_ref()) {
            body = body.child(callout(
                "callout",
                IconName::Users,
                true,
                m::settings_ceremony_family_start_callout_title(
                    seats,
                    format_bytes(plan.storage_bytes_per_mailbox),
                ),
                m::settings_ceremony_family_start_callout_body(),
                theme,
            ));
        }
        let ready = self.ready(cx);
        let cancel = cx.weak_entity();
        let this = cx.weak_entity();
        shell(
            "family-start-ceremony",
            IconName::Users,
            m::settings_ceremony_family_eyebrow(),
            m::settings_ceremony_family_start_title(),
            None,
            theme,
        )
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
        .child(body)
        .footer(
            Button::new("family-start-cancel")
                .variant(Variant::Neutral)
                .label(m::common_cancel())
                .disabled(self.busy)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = cancel.update(cx, |this, cx| this.close(cx));
                }),
        )
        .footer(
            Button::new("family-start-submit")
                .primary()
                .label(m::settings_ceremony_family_start_submit())
                .trailing(IconName::ArrowRight)
                .busy(self.busy)
                .busy_label(m::settings_ceremony_family_start_creating())
                .disabled(!ready && !self.busy)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.submit(cx));
                }),
        )
    }
}
