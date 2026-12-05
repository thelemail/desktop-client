use std::sync::Arc;

use gpui_kit::{App, Context, SharedString, Window};
use thelemail_core::Core;
use thelemail_core::mailbox::present::QuickAction;
use thelemail_core::mailbox::{
    self, ActionError, LabelOutcome, MailFolder, MoveTarget, SystemFolder, Verb, home_of,
};
use thelemail_i18n::m;
use thelemail_ui::overlay::{Toast, Toasts};

use super::Reader;
use crate::mail::folders;
use crate::services::Services;
use thelemail_i18n::dates::format_when_long;

pub fn quick(
    reader: &mut Reader,
    action: QuickAction,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    let Some(id) = reader
        .open
        .as_ref()
        .map(|o| SharedString::from(o.id.clone()))
    else {
        return;
    };
    reader
        .list
        .update(cx, |list, cx| list.quick(&id, action, window, cx));
}

pub fn star(reader: &mut Reader, id: &str, window: &mut Window, cx: &mut Context<Reader>) {
    let id = SharedString::from(id.to_owned());
    reader.list.update(cx, |list, cx| {
        list.quick(&id, QuickAction::Star, window, cx)
    });
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

fn advance(reader: &mut Reader, id: &str, cx: &mut Context<Reader>) {
    let id = id.to_owned();
    reader
        .list
        .update(cx, |list, cx| list.advance_past(&id, cx));
}

fn run(
    reader: &Reader,
    verb: Verb,
    id: &str,
    failed: &'static str,
    toast: Option<String>,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    run_undoable(reader, verb, id, failed, toast, None, window, cx);
}

#[allow(clippy::too_many_arguments)]
fn run_undoable(
    reader: &Reader,
    verb: Verb,
    id: &str,
    failed: &'static str,
    toast: Option<String>,
    undone: Option<&'static str>,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    let core = core(cx);
    let account = reader.account_id.clone();
    let target = id.to_owned();
    let work = cx.global::<Services>().runtime().spawn({
        let core = core.clone();
        let account = account.clone();
        async move { mailbox::act(&core, &account, &target, verb).await }
    });
    let runtime = cx.global::<Services>().runtime().clone();
    cx.spawn_in(window, async move |_, cx| {
        let result = work.await;
        let _ = cx.update(|window, cx| match result {
            Ok(Ok(undo)) => {
                let Some(text) = toast else {
                    return;
                };
                let mut note = Toast::success(text);
                if let Some(undo) = undo {
                    note = note.undo(move |window, cx| {
                        let (core, account, undo) = (core.clone(), account.clone(), undo.clone());
                        let job = runtime
                            .spawn(async move { mailbox::undo(&core, &account, undo).await });
                        window
                            .spawn(cx, async move |cx| {
                                let note = match (job.await, undone) {
                                    (Ok(Ok(())), Some(text)) => Some(Toast::success(text)),
                                    (Ok(Ok(())), None) => None,
                                    _ => Some(Toast::error(m::mail_err_undo())),
                                };
                                if let Some(note) = note {
                                    let _ = cx.update(|window, cx| {
                                        Toasts::push(window, cx, note);
                                    });
                                }
                            })
                            .detach();
                    });
                }
                Toasts::push(window, cx, note);
            }
            _ => {
                Toasts::push(window, cx, Toast::error(failed));
            }
        });
    })
    .detach();
}

pub fn snooze(
    reader: &mut Reader,
    id: &str,
    when: jiff::ZonedDateTime,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    let iso = when.timestamp().to_string();
    let label = format_when_long(
        when.timestamp().as_millisecond(),
        reader.now_ms,
        &reader.style,
    );
    advance(reader, id, cx);
    run_undoable(
        reader,
        Verb::Snooze(iso),
        id,
        m::mail_err_snooze(),
        Some(m::mail_toast_snoozed_until(label)),
        Some(m::mail_toast_snooze_cancelled()),
        window,
        cx,
    );
}

pub fn unsnooze(reader: &mut Reader, id: &str, window: &mut Window, cx: &mut Context<Reader>) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    let core = core(cx);
    let Some(row) = core.mailbox().find_any(&reader.account_id, id) else {
        return;
    };
    let home = home_of(&core, &reader.account_id, &row);
    let names = reader.names(cx);
    let text = match &home {
        MailFolder::System(SystemFolder::Archive) => m::mail_toast_moved_back_archive().to_owned(),
        MailFolder::Folder(folder) => match names.folder(folder.as_str()) {
            Some(name) => m::mail_toast_moved_back_to_folder(name),
            None => m::mail_toast_back_in_inbox().to_owned(),
        },
        _ => m::mail_toast_back_in_inbox().to_owned(),
    };
    if reader.folder.is(SystemFolder::Snoozed) {
        advance(reader, id, cx);
    }
    run(
        reader,
        Verb::Unsnooze,
        id,
        m::mail_err_unsnooze(),
        Some(text),
        window,
        cx,
    );
}

pub fn move_to(
    reader: &mut Reader,
    id: &str,
    target: MoveTarget,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    let names = reader.names(cx);
    let (verb, failed, text) = match target {
        MoveTarget::Inbox => (
            Verb::Inbox,
            m::mail_err_move_inbox(),
            m::mail_toast_moved_inbox().to_owned(),
        ),
        MoveTarget::Archive => (
            Verb::Archive,
            m::mail_err_archive(),
            m::mail_toast_archived().to_owned(),
        ),
        MoveTarget::Folder(folder) => {
            let name = names
                .folder(&folder)
                .unwrap_or_else(|| folders::name(SystemFolder::Inbox).to_owned());
            (
                Verb::Move(folder),
                m::mail_err_move_folder(),
                m::mail_toast_moved_to_folder(name),
            )
        }
    };
    advance(reader, id, cx);
    run(reader, verb, id, failed, Some(text), window, cx);
}

pub fn archive_replied(
    reader: &mut Reader,
    open: &str,
    conversation: &str,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    advance(reader, open, cx);
    run(
        reader,
        Verb::Archive,
        conversation,
        m::mail_err_archive(),
        Some(m::mail_toast_reply_sent_archived().to_owned()),
        window,
        cx,
    );
}

pub fn label(
    reader: &mut Reader,
    ids: Vec<String>,
    add: Vec<String>,
    remove: Vec<String>,
    archive: bool,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    if crate::lifecycle::grace::blocked(&reader.account_id, window, cx) {
        return;
    }
    let core = core(cx);
    let account = reader.account_id.clone();
    let conversation = ids.len() == 1 && reader.open.as_ref().is_some_and(|o| o.id == ids[0]);
    let first = ids.first().cloned();
    let job = cx.global::<Services>().runtime().spawn({
        let core = core.clone();
        let account = account.clone();
        let ids = ids.clone();
        async move { mailbox::label(&core, &account, &ids, &add, &remove, conversation).await }
    });
    if archive && let Some(id) = &first {
        move_to(reader, id, MoveTarget::Archive, window, cx);
    }
    cx.spawn_in(window, async move |_, cx| {
        let result = job.await;
        let _ = cx.update(|window, cx| {
            let toast = match result {
                Ok(Ok(LabelOutcome::Ok)) if !archive => {
                    Some(Toast::success(m::mail_toast_labels_updated()))
                }
                Ok(Ok(LabelOutcome::Ok)) => None,
                Ok(Ok(LabelOutcome::TooManyLabels)) => {
                    Some(Toast::error(m::mail_err_too_many_labels()))
                }
                Ok(Ok(LabelOutcome::Missing(_)))
                | Ok(Err(ActionError::Failed(_) | ActionError::Partial { .. }))
                | Err(_) => Some(Toast::error(m::mail_reader_labels_failed())),
            };
            if let Some(toast) = toast {
                Toasts::push(window, cx, toast);
            }
        });
    })
    .detach();
}
