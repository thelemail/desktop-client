use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
    relative,
};
use thelemail_core::api::messages::ReportKind;
use thelemail_core::mailbox::{self, report};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{ConfirmDialog, Toast, Toasts};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use super::MessageList;
use crate::services::Services;

#[derive(Clone)]
pub(super) enum SpamTarget {
    One(String),
    Many(Vec<String>),
}

pub(super) struct Consent {
    target: SpamTarget,
    busy: bool,
    error: Option<SharedString>,
}

impl MessageList {
    pub(super) fn request_spam(
        &mut self,
        target: SpamTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { report::header_consent(&core, &account).await });
        cx.spawn_in(window, async move |this, cx| {
            let saved = work.await.ok().and_then(Result::ok).flatten();
            let _ = this.update_in(cx, |this, window, cx| match saved {
                Some(share) => this.report_spam(target, share, window, cx),
                None => {
                    this.consent = Some(Consent {
                        target,
                        busy: false,
                        error: None,
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn answer_consent(&mut self, share: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(consent) = self.consent.as_mut() else {
            return;
        };
        if consent.busy {
            return;
        }
        consent.busy = true;
        consent.error = None;
        cx.notify();
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let work = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { report::save_header_consent(&core, &account, share).await });
        cx.spawn_in(window, async move |this, cx| {
            let saved = matches!(work.await, Ok(Ok(())));
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(consent) = this.consent.as_mut() else {
                    return;
                };
                if saved {
                    let target = consent.target.clone();
                    this.consent = None;
                    this.report_spam(target, share, window, cx);
                } else {
                    consent.busy = false;
                    consent.error = Some(m::mail_spam_consent_save_failed().into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn dismiss_consent(&mut self, cx: &mut Context<Self>) {
        if self.consent.as_ref().is_some_and(|c| !c.busy) {
            self.consent = None;
            cx.notify();
        }
    }

    fn report_spam(
        &mut self,
        target: SpamTarget,
        share: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            SpamTarget::One(id) => self.report_one(id, share, window, cx),
            SpamTarget::Many(ids) => self.report_many(ids, share, window, cx),
        }
    }

    fn report_one(&mut self, id: String, share: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.advance_past(&id, cx);
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let work =
            runtime.spawn({
                let (core, account) = (core.clone(), account.clone());
                async move {
                    report::report_and_spam(&core, &account, &id, ReportKind::Spam, share).await
                }
            });
        cx.spawn_in(window, async move |_, cx| {
            let result = work.await;
            let _ = cx.update(|window, cx| {
                let toast = match result {
                    Ok(Ok(done)) => {
                        let toast = Toast::success(m::mail_toast_reported_spam());
                        match done.undo {
                            Some(undo) => toast.undo(move |window, cx| {
                                let (core, account, undo) =
                                    (core.clone(), account.clone(), undo.clone());
                                let job = runtime.spawn(async move {
                                    mailbox::undo(&core, &account, undo).await
                                });
                                window
                                    .spawn(cx, async move |cx| {
                                        let note = match job.await {
                                            Ok(Ok(())) => {
                                                Toast::success(m::mail_toast_moved_back_inbox())
                                            }
                                            _ => Toast::error(m::mail_err_undo()),
                                        };
                                        let _ = cx.update(|window, cx| {
                                            Toasts::push(window, cx, note);
                                        });
                                    })
                                    .detach();
                            }),
                            None => toast,
                        }
                    }
                    _ => Toast::error(m::mail_err_report()),
                };
                Toasts::push(window, cx, toast);
            });
        })
        .detach();
    }
}

pub(super) fn consent_dialog(
    list: &MessageList,
    theme: Theme,
    cx: &mut Context<MessageList>,
) -> Option<AnyElement> {
    let consent = list.consent.as_ref()?;
    let this = cx.entity().downgrade();
    let on = |share: bool| {
        let this = this.clone();
        move |window: &mut Window, cx: &mut App| {
            this.update(cx, |l, cx| l.answer_consent(share, window, cx))
                .ok();
        }
    };
    let close = {
        let this = this.clone();
        move |_: &mut Window, cx: &mut App| {
            this.update(cx, |l, cx| l.dismiss_consent(cx)).ok();
        }
    };
    let text = |copy: &'static str| {
        div()
            .font_family(FONT_SANS.name)
            .text_size(px(14.0 * FONT_SANS.size_adjust))
            .line_height(relative(1.55))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(copy)
    };
    Some(
        ConfirmDialog::new(
            "mail-spam-consent",
            m::mail_spam_consent_title(),
            m::mail_spam_consent_confirm(),
        )
        .open(true)
        .icon(IconName::ShieldCheck)
        .cancel_label(m::mail_spam_consent_decline())
        .busy(consent.busy)
        .error(consent.error.clone())
        .theme(theme)
        .child(text(m::mail_spam_consent_body()))
        .child(text(m::mail_spam_consent_remember()))
        .on_confirm(on(true))
        .on_cancel(on(false))
        .on_close(close)
        .into_any_element(),
    )
}
