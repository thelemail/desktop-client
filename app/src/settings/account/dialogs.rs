use gpui_kit::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement, Render, Styled,
    Text, Window, div,
};
use thelemail_core::members::{self, rules};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;
use thelemail_ui::zoom::px;

use super::points;
use crate::services::Services;
use crate::settings::addresses::text;
use crate::settings::security::declined;
use crate::settings::task;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogEvent {
    Done,
    Closed,
}

pub struct LeaveFamily {
    account_id: String,
    family: String,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<DialogEvent> for LeaveFamily {}

impl LeaveFamily {
    pub fn new(account_id: String, family: String) -> Self {
        Self {
            account_id,
            family,
            busy: false,
            error: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let id = self.account_id.clone();
        task::run(
            cx,
            async move { members::leave(&core, &id).await },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(DialogEvent::Done),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("members: leaving the family failed: {err:?}");
                        this.error = Some(rules::workspace_error(&err, || {
                            m::settings_family_leave_failed().to_owned()
                        }));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(DialogEvent::Closed);
        }
    }
}

impl Render for LeaveFamily {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        let body = div()
            .id("family-leave-body")
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_family_leave_lede().into(),
            )))
            .child(points(
                "points",
                vec![
                    (
                        IconName::Inbox,
                        m::settings_family_leave_point_keep().to_owned(),
                    ),
                    (
                        IconName::CalendarXmark,
                        m::settings_family_leave_point_calendar().to_owned(),
                    ),
                    (
                        IconName::User,
                        m::settings_family_leave_point_unseen(&self.family),
                    ),
                ],
                true,
                theme,
            ));
        ConfirmDialog::new(
            "family-leave",
            m::settings_family_leave_title(&self.family),
            if self.busy {
                m::settings_family_leaving()
            } else {
                m::settings_family_leave_submit()
            },
        )
        .open(true)
        .danger()
        .wide()
        .icon(IconName::ArrowRightFromBracket)
        .subtitle(m::settings_member_title_family())
        .cancel_label(m::settings_family_leave_stay())
        .busy(self.busy)
        .error(self.error.clone())
        .theme(theme)
        .child(body)
        .on_confirm(move |_, cx| {
            let _ = confirm.update(cx, |this, cx| this.submit(cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
    }
}

pub struct RemoveMember {
    account_id: String,
    member_id: String,
    name: String,
    email: String,
    busy: bool,
    error: Option<String>,
}

impl EventEmitter<DialogEvent> for RemoveMember {}

impl RemoveMember {
    pub fn new(account_id: String, member_id: String, name: String, email: String) -> Self {
        Self {
            account_id,
            member_id,
            name,
            email,
            busy: false,
            error: None,
        }
    }

    fn first_name(&self) -> String {
        self.name
            .split_whitespace()
            .next()
            .unwrap_or(&self.name)
            .to_owned()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let (id, member) = (self.account_id.clone(), self.member_id.clone());
        task::run(
            cx,
            async move { members::remove(&core, &id, &member).await },
            |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => cx.emit(DialogEvent::Done),
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("members: removing a family member failed: {err:?}");
                        this.error = Some(rules::workspace_error(&err, || {
                            m::settings_family_remove_failed().to_owned()
                        }));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(DialogEvent::Closed);
        }
    }
}

impl Render for RemoveMember {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let confirm = cx.weak_entity();
        let close = cx.weak_entity();
        let body = div()
            .id("family-remove-body")
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(text(13.5, ColorToken::Fg, theme).child(Text::new(
                "lede".into(),
                m::settings_family_remove_lede().into(),
            )))
            .child(points(
                "points",
                vec![
                    (
                        IconName::Inbox,
                        m::settings_family_remove_point_free(&self.email),
                    ),
                    (
                        IconName::CalendarXmark,
                        m::settings_family_remove_point_calendar().to_owned(),
                    ),
                    (
                        IconName::UserPlus,
                        m::settings_family_remove_point_reinvite().to_owned(),
                    ),
                ],
                true,
                theme,
            ));
        let label = if self.busy {
            m::settings_family_removing().to_owned()
        } else {
            m::settings_family_remove_submit(self.first_name())
        };
        ConfirmDialog::new(
            "family-remove",
            m::settings_family_remove_title(&self.name),
            label,
        )
        .open(true)
        .danger()
        .wide()
        .icon(IconName::UserMinus)
        .subtitle(m::settings_member_title_family())
        .cancel_label(m::settings_family_remove_keep())
        .busy(self.busy)
        .error(self.error.clone())
        .theme(theme)
        .child(body)
        .on_confirm(move |_, cx| {
            let _ = confirm.update(cx, |this, cx| this.submit(cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
    }
}
