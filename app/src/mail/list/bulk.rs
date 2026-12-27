use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, Subscription, Window, accesskit, div,
};
use thelemail_core::Core;
use thelemail_core::api::messages::{ReportKind, SelectionCount};
use thelemail_core::collections::picker::{LabelTally, label_states_from_tallies};
use thelemail_core::mailbox::present::BulkAction;
use thelemail_core::mailbox::report;
use thelemail_core::mailbox::selection::{self, JobEnd, JobReport, Step};
use thelemail_core::mailbox::{
    self, ActionError, LabelOutcome, MailFolder, MailRow, MoveTarget, SystemFolder, Undo, Verb,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::feedback::Link;
use thelemail_ui::overlay::{Toast, Toasts};
use thelemail_ui::spinner::Spinner;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use super::MessageList;
use super::selection::{Matching, offer_matching};
use crate::mail::folders;
use crate::mail::picker::{CollectionPicker, Kind, Picked, Setup};
use crate::services::Services;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobVerb {
    Moving,
    Archiving,
    Labelling,
}

pub struct Job {
    pub verb: JobVerb,
    pub done: u64,
    pub total: u64,
    pub stopping: bool,
    stop: Arc<AtomicBool>,
}

pub enum Count {
    Counting,
    Ready(SelectionCount),
    Failed,
}

pub struct BulkPicker {
    pub kind: Kind,
    pub entity: Entity<CollectionPicker>,
    closed: bool,
    _events: Subscription,
}

type Text = Box<dyn Fn(usize) -> String + Send>;
type Partial = fn(usize, usize) -> String;

struct Texts {
    done: Text,
    partial: Partial,
    failed: &'static str,
}

fn job_verb(step: &Step) -> JobVerb {
    match step {
        Step::Labels { .. } => JobVerb::Labelling,
        Step::Move(MoveTarget::Archive) => JobVerb::Archiving,
        Step::Move(_) => JobVerb::Moving,
    }
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

fn tally(row: &MailRow) -> LabelTally {
    match (&row.label_counts, row.thread_count) {
        (Some(counts), Some(total)) if total > 1 => LabelTally {
            counts: counts.clone(),
            total,
        },
        _ => LabelTally::of(&row.labels),
    }
}

fn is_inbox(folder: &MailFolder) -> bool {
    folder.is(SystemFolder::Inbox) || folder.is(SystemFolder::Sent)
}

impl MessageList {
    fn selected_rows(&self, cx: &App) -> Vec<MailRow> {
        let mailbox = core(cx);
        self.selected_ids()
            .iter()
            .filter_map(|id| mailbox.mailbox().find_any(&self.account_id, id))
            .collect()
    }

    pub fn selected_ids(&self) -> Vec<String> {
        let ids = self
            .layout
            .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
        self.selection.ordered(ids)
    }

    pub fn toggle_all(&mut self, cx: &mut Context<Self>) {
        let ids = self
            .layout
            .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
        if self.selection.matching().is_some() || self.selection.all_checked(ids.clone()) {
            self.selection.clear();
        } else {
            self.selection.all(ids);
        }
        cx.notify();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        self.bulk_picker = None;
        cx.notify();
    }

    pub fn view_name(&self, cx: &App) -> String {
        self.title(cx).map(|t| t.to_string()).unwrap_or_default()
    }

    pub fn matching_offer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<&Count> {
        let ids = self
            .layout
            .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
        let offered = offer_matching(
            self.selection.all_checked(ids),
            self.snapshot.exhausted,
            self.view.selector().is_some(),
            self.selection.matching().is_some(),
            self.job.is_some(),
        );
        if !offered {
            return None;
        }
        if self
            .count
            .as_ref()
            .is_none_or(|(key, _)| *key != self.view_key)
        {
            self.count = Some((self.view_key.clone(), Count::Counting));
            let core = core(cx);
            let account = self.account_id.clone();
            let view = self.view.clone();
            let key = self.view_key.clone();
            let work = cx
                .global::<Services>()
                .runtime()
                .spawn(async move { selection::count(&core, &account, &view).await });
            cx.spawn_in(window, async move |this, cx| {
                let found = match work.await {
                    Ok(Ok(Some(count))) => Count::Ready(count),
                    _ => Count::Failed,
                };
                let _ = this.update(cx, |l, cx| {
                    if l.count.as_ref().is_some_and(|(k, _)| *k == key) {
                        l.count = Some((key, found));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.count.as_ref().map(|(_, count)| count)
    }

    pub fn select_matching(&mut self, cx: &mut Context<Self>) {
        let Some((key, Count::Ready(count))) = &self.count else {
            return;
        };
        if *key != self.view_key {
            return;
        }
        let Some(selector) = selection::frozen(&self.view, count) else {
            return;
        };
        self.selection.select_matching(Matching {
            selector,
            count: count.clone(),
        });
        cx.notify();
    }

    pub fn bulk(&mut self, action: BulkAction, window: &mut Window, cx: &mut Context<Self>) {
        if action != BulkAction::Read
            && crate::lifecycle::grace::blocked(&self.account_id, window, cx)
        {
            return;
        }
        if self.selection.matching().is_some() {
            match action {
                BulkAction::Archive => {
                    self.run_job(vec![Step::Move(MoveTarget::Archive)], window, cx)
                }
                BulkAction::Move => self.open_bulk_picker(Kind::Move, window, cx),
                BulkAction::Labels => self.open_bulk_picker(Kind::Label, window, cx),
                _ => {}
            }
            return;
        }
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        let (verb, copy) = match action {
            BulkAction::Move => return self.open_bulk_picker(Kind::Move, window, cx),
            BulkAction::Labels => return self.open_bulk_picker(Kind::Label, window, cx),
            BulkAction::Delete => {
                self.bulk_delete = Some(ids);
                cx.notify();
                return;
            }
            BulkAction::Archive => return self.move_selected(ids, MoveTarget::Archive, window, cx),
            BulkAction::Read => (
                Verb::Read,
                Texts {
                    done: Box::new(m::mail_bulk_read),
                    partial: |ok, failed| m::mail_bulk_read_partial(ok, failed),
                    failed: m::mail_bulk_read_failed(),
                },
            ),
            BulkAction::Restore => (
                Verb::Restore,
                Texts {
                    done: Box::new(m::mail_bulk_restored),
                    partial: |ok, failed| m::mail_bulk_restored_partial(ok, failed),
                    failed: m::mail_bulk_restore_failed(),
                },
            ),
            BulkAction::Spam => {
                return self.request_spam(super::spam::SpamTarget::Many(ids), window, cx);
            }
            BulkAction::Trash => (
                Verb::Trash,
                Texts {
                    done: Box::new(m::mail_bulk_trashed),
                    partial: |ok, failed| m::mail_bulk_trashed_partial(ok, failed),
                    failed: m::mail_bulk_trash_failed(),
                },
            ),
        };
        let moves = verb != Verb::Read;
        let core = core(cx);
        let undo = moves.then(|| mailbox::returns(&core, &self.account_id, &ids));
        self.leave_selection(&ids, moves, cx);
        let account = self.account_id.clone();
        let work = cx.global::<Services>().runtime().spawn(async move {
            let outcome = mailbox::act_many(&core, &account, &ids, verb).await;
            (outcome.ok, outcome.failed)
        });
        self.report(work, copy, undo, window, cx);
    }

    pub(super) fn report_many(
        &mut self,
        ids: Vec<String>,
        share: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copy = Texts {
            done: Box::new(m::mail_bulk_reported),
            partial: |ok, failed| m::mail_bulk_reported_partial(ok, failed),
            failed: m::mail_bulk_report_failed(),
        };
        let core = core(cx);
        self.leave_selection(&ids, true, cx);
        let account = self.account_id.clone();
        let work = cx.global::<Services>().runtime().spawn(async move {
            report::report_and_spam_many(&core, &account, &ids, ReportKind::Spam, share).await
        });
        self.report(work, copy, None, window, cx);
    }

    fn leave_selection(&mut self, ids: &[String], moves: bool, cx: &mut Context<Self>) {
        self.selection.clear();
        self.bulk_picker = None;
        if moves && self.open.as_ref().is_some_and(|open| ids.contains(open)) {
            self.close(cx);
        }
        cx.notify();
    }

    fn move_selected(
        &mut self,
        ids: Vec<String>,
        target: MoveTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let copy = self.move_texts(&target);
        let core = core(cx);
        let undo = Some(mailbox::returns(&core, &self.account_id, &ids));
        self.leave_selection(&ids, true, cx);
        let account = self.account_id.clone();
        let work = cx.global::<Services>().runtime().spawn(async move {
            let outcome = mailbox::move_many(&core, &account, &ids, target, true).await;
            (outcome.ok, outcome.failed)
        });
        self.report(work, copy, undo, window, cx);
    }

    fn move_texts(&self, target: &MoveTarget) -> Texts {
        match target {
            MoveTarget::Archive => Texts {
                done: Box::new(m::mail_bulk_archived),
                partial: |ok, failed| m::mail_bulk_archived_partial(ok, failed),
                failed: m::mail_bulk_archive_failed(),
            },
            MoveTarget::Inbox => Texts {
                done: Box::new(m::mail_bulk_moved_inbox),
                partial: |ok, failed| m::mail_bulk_moved_partial(ok, failed),
                failed: m::mail_err_move_inbox(),
            },
            MoveTarget::Folder(id) => {
                let name = self
                    .names
                    .as_ref()
                    .and_then(|n| n.folder(id))
                    .unwrap_or_default();
                Texts {
                    done: Box::new(move |n| m::mail_bulk_moved_to_folder(n, &name)),
                    partial: |ok, failed| m::mail_bulk_moved_partial(ok, failed),
                    failed: m::mail_err_move_folder(),
                }
            }
        }
    }

    fn report(
        &mut self,
        work: tokio::task::JoinHandle<(usize, usize)>,
        copy: Texts,
        undo: Option<Vec<Undo>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = core(cx);
        let account = self.account_id.clone();
        let runtime = cx.global::<Services>().runtime().clone();
        cx.spawn_in(window, async move |_, cx| {
            let (ok, failed) = work.await.unwrap_or((0, 1));
            let _ = cx.update(|window, cx| {
                let toast = if ok == 0 {
                    Toast::error(copy.failed)
                } else if failed > 0 {
                    Toast::error((copy.partial)(ok, failed))
                } else {
                    Toast::success((copy.done)(ok))
                };
                let toast = match undo.filter(|_| ok > 0) {
                    Some(undo) => toast.undo(move |window, cx| {
                        let (core, account, undo) = (core.clone(), account.clone(), undo.clone());
                        let job = runtime
                            .spawn(async move { mailbox::undo_many(&core, &account, undo).await });
                        window
                            .spawn(cx, async move |cx| {
                                if !matches!(job.await, Ok(Ok(()))) {
                                    let _ = cx.update(|window, cx| {
                                        Toasts::push(window, cx, Toast::error(m::mail_err_undo()));
                                    });
                                }
                            })
                            .detach();
                    }),
                    None => toast,
                };
                Toasts::push(window, cx, toast);
            });
        })
        .detach();
    }

    pub fn confirm_bulk_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        let Some(ids) = self.bulk_delete.take() else {
            return;
        };
        self.leave_selection(&ids, true, cx);
        let core = core(cx);
        let account = self.account_id.clone();
        let work = cx.global::<Services>().runtime().spawn(async move {
            let outcome = mailbox::delete_forever(&core, &account, &ids).await;
            (outcome.ok, outcome.failed)
        });
        self.report(
            work,
            Texts {
                done: Box::new(m::mail_bulk_deleted),
                partial: |ok, failed| m::mail_bulk_deleted_partial(ok, failed),
                failed: m::mail_bulk_delete_failed(),
            },
            None,
            window,
            cx,
        );
    }

    fn label_selected(
        &mut self,
        ids: Vec<String>,
        add: Vec<String>,
        remove: Vec<String>,
        archive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = core(cx);
        let account = self.account_id.clone();
        let job = cx.global::<Services>().runtime().spawn({
            let ids = ids.clone();
            async move { mailbox::label(&core, &account, &ids, &add, &remove, true).await }
        });
        if archive {
            self.move_selected(ids, MoveTarget::Archive, window, cx);
        }
        cx.spawn_in(window, async move |_, cx| {
            let result = job.await;
            let _ = cx.update(|window, cx| {
                let toast = match result {
                    Ok(Ok(LabelOutcome::Ok)) if archive => None,
                    Ok(Ok(LabelOutcome::Ok)) => {
                        Some(Toast::success(m::mail_toast_labels_updated()))
                    }
                    Ok(Ok(LabelOutcome::TooManyLabels)) => {
                        Some(Toast::error(m::mail_err_too_many_labels()))
                    }
                    Ok(Ok(LabelOutcome::Missing(n))) => {
                        Some(Toast::error(m::mail_bulk_labels_partial(n as u64)))
                    }
                    Ok(Err(ActionError::Failed(_) | ActionError::Partial { .. })) | Err(_) => {
                        Some(Toast::error(m::mail_reader_labels_failed()))
                    }
                };
                if let Some(toast) = toast {
                    Toasts::push(window, cx, toast);
                }
            });
        })
        .detach();
    }

    pub fn open_bulk_picker(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        if self.bulk_picker_open(kind) {
            self.close_bulk_picker(window, cx);
            return;
        }
        if self.selection.is_empty() || self.job.is_some() {
            return;
        }
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        let view = self.view_name(cx);
        let setup = match self.selection.matching() {
            Some(matching) => Setup {
                initial: if kind == Kind::Label {
                    label_states_from_tallies(&[LabelTally {
                        counts: matching.count.label_counts.clone(),
                        total: matching.count.messages.max(1),
                    }])
                } else {
                    Default::default()
                },
                current_folder: match &self.folder {
                    MailFolder::Folder(id) => Some(id.clone()),
                    _ => None,
                },
                hide_inbox: self.folder.is(SystemFolder::Inbox),
                hide_archive: self.folder.is(SystemFolder::Archive),
                scope: Some(m::mail_scope_query(matching.count.units, &view)),
                future: true,
            },
            None => {
                let rows = self.selected_rows(cx);
                let threads = rows.iter().any(|r| r.thread_count.unwrap_or(1) > 1);
                let messages: u64 = rows.iter().map(|r| r.thread_count.unwrap_or(1)).sum();
                let same_folder = rows
                    .first()
                    .and_then(|r| match &r.folder {
                        MailFolder::Folder(id) => Some(id.clone()),
                        _ => None,
                    })
                    .filter(|id| {
                        rows.iter()
                            .all(|r| r.folder == MailFolder::Folder(id.clone()))
                    });
                Setup {
                    initial: if kind == Kind::Label {
                        let tallies: Vec<LabelTally> = rows.iter().map(tally).collect();
                        label_states_from_tallies(&tallies)
                    } else {
                        Default::default()
                    },
                    current_folder: same_folder,
                    hide_inbox: !rows.is_empty() && rows.iter().all(|r| is_inbox(&r.folder)),
                    hide_archive: !rows.is_empty()
                        && rows.iter().all(|r| r.folder.is(SystemFolder::Archive)),
                    scope: threads.then(|| m::mail_scope_bulk(rows.len(), messages)),
                    future: threads,
                }
            }
        };
        let account = self.account_id.clone();
        let entity = cx.new(|cx| CollectionPicker::new(kind, account, setup, window, cx));
        let events = cx.subscribe_in(&entity, window, |this, _, picked: &Picked, window, cx| {
            this.finish_bulk_picker();
            this.bulk_picked(picked.clone(), window, cx);
        });
        self.bulk_picker = Some(BulkPicker {
            kind,
            entity,
            closed: false,
            _events: events,
        });
        cx.notify();
    }

    pub fn close_bulk_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entity) = self.finish_bulk_picker() else {
            return;
        };
        if let Some(picked) = entity.update(cx, |p, cx| p.dismissed(cx)) {
            self.bulk_picked(picked, window, cx);
        }
        cx.notify();
    }

    pub fn bulk_picker_open(&self, kind: Kind) -> bool {
        self.bulk_picker
            .as_ref()
            .is_some_and(|p| p.kind == kind && !p.closed)
    }

    pub fn bulk_picker_shown(&self, kind: Kind) -> Option<Entity<CollectionPicker>> {
        self.bulk_picker
            .as_ref()
            .filter(|p| p.kind == kind)
            .map(|p| p.entity.clone())
    }

    fn finish_bulk_picker(&mut self) -> Option<Entity<CollectionPicker>> {
        let picker = self.bulk_picker.as_mut().filter(|p| !p.closed)?;
        picker.closed = true;
        Some(picker.entity.clone())
    }

    fn bulk_picked(&mut self, picked: Picked, window: &mut Window, cx: &mut Context<Self>) {
        if self.selection.matching().is_some() {
            let steps = match picked {
                Picked::Move(target) => vec![Step::Move(target)],
                Picked::LabelArchive(id) => vec![
                    Step::Labels {
                        add: vec![id],
                        remove: Vec::new(),
                    },
                    Step::Move(MoveTarget::Archive),
                ],
                Picked::Labels { add, remove } => vec![Step::Labels { add, remove }],
            };
            self.run_job(steps, window, cx);
            return;
        }
        let ids = self.selected_ids();
        if ids.is_empty() {
            return;
        }
        match picked {
            Picked::Move(target) => self.move_selected(ids, target, window, cx),
            Picked::LabelArchive(id) => {
                self.label_selected(ids, vec![id], Vec::new(), true, window, cx)
            }
            Picked::Labels { add, remove } => {
                self.label_selected(ids, add, remove, false, window, cx)
            }
        }
    }

    fn run_job(&mut self, steps: Vec<Step>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(matching) = self.selection.matching().cloned() else {
            return;
        };
        if self.job.is_some() || steps.is_empty() {
            return;
        }
        let leaves = steps.iter().any(|s| !matches!(s, Step::Labels { .. }));
        if leaves && self.open.is_some() {
            self.close(cx);
        }
        self.selection.clear();
        self.bulk_picker = None;
        let total = matching.count.units;
        let stop = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            verb: job_verb(&steps[0]),
            done: 0,
            total,
            stopping: false,
            stop: stop.clone(),
        });
        cx.notify();
        let (tx, rx) = async_channel::unbounded::<(usize, u64)>();
        let core = core(cx);
        let account = self.account_id.clone();
        let run_steps = steps.clone();
        let work = cx.global::<Services>().runtime().spawn(async move {
            selection::run(
                &core,
                &account,
                &matching.selector,
                &run_steps,
                total,
                &stop,
                |step, done| {
                    let _ = tx.try_send((step, done));
                },
            )
            .await
        });
        let names = self.names.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok((step, done)) = rx.recv().await {
                let verb = steps.get(step).map(job_verb);
                let _ = this.update(cx, |l, cx| {
                    if let (Some(job), Some(verb)) = (l.job.as_mut(), verb) {
                        job.verb = verb;
                        job.done = done;
                        cx.notify();
                    }
                });
            }
            let report = work.await.ok();
            let _ = this.update_in(cx, |l, window, cx| {
                l.job = None;
                cx.notify();
                if let Some(report) = report {
                    l.job_ended(report, &steps, names.as_deref(), window, cx);
                } else {
                    Toasts::push(window, cx, Toast::error(m::mail_selection_failed(0, total)));
                }
            });
        })
        .detach();
    }

    pub fn stop_job(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.job.as_mut() {
            job.stopping = true;
            job.stop.store(true, Ordering::Release);
            cx.notify();
        }
    }

    fn job_ended(
        &mut self,
        report: JobReport,
        steps: &[Step],
        names: Option<&crate::mail::names::Names>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = steps.get(report.step).cloned();
        let toast = match report.end {
            JobEnd::Failed => Toast::error(m::mail_selection_failed(report.done, report.total)),
            JobEnd::Stopped => Toast::info(m::mail_selection_stopped(report.done, report.total)),
            JobEnd::Done if report.limited > 0 && report.retry.is_empty() => {
                Toast::error(m::mail_err_too_many_labels())
            }
            JobEnd::Done if !report.retry.is_empty() => {
                let retry = report.retry.clone();
                let this = cx.entity().downgrade();
                Toast::error(m::mail_selection_some_failed(retry.len() as u64)).action(
                    m::mail_selection_retry(),
                    move |window, cx| {
                        let (retry, last) = (retry.clone(), last.clone());
                        this.update(cx, |l, cx| l.retry_failed(retry, last, window, cx))
                            .ok();
                    },
                )
            }
            JobEnd::Done => Toast::success(match last {
                Some(Step::Labels { .. }) | None => m::mail_toast_labels_updated().to_owned(),
                Some(Step::Move(MoveTarget::Archive)) => m::mail_bulk_archived(report.total),
                Some(Step::Move(MoveTarget::Inbox)) => m::mail_bulk_moved_inbox(report.total),
                Some(Step::Move(MoveTarget::Folder(id))) => m::mail_bulk_moved_to_folder(
                    report.total,
                    names
                        .and_then(|n| n.folder(&id))
                        .unwrap_or_else(|| folders::name(SystemFolder::Inbox).to_owned()),
                ),
            }),
        };
        Toasts::push(window, cx, toast);
    }

    fn retry_failed(
        &mut self,
        ids: Vec<String>,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = core(cx);
        let account = self.account_id.clone();
        match step {
            Some(Step::Move(target)) => {
                let texts = self.move_texts(&target);
                let work = cx.global::<Services>().runtime().spawn(async move {
                    let outcome = mailbox::move_many(&core, &account, &ids, target, false).await;
                    (outcome.ok, outcome.failed)
                });
                self.report(work, texts, None, window, cx);
            }
            Some(Step::Labels { add, remove }) => {
                let work = cx.global::<Services>().runtime().spawn(async move {
                    mailbox::label(&core, &account, &ids, &add, &remove, false).await
                });
                cx.spawn_in(window, async move |_, cx| {
                    let ok = matches!(work.await, Ok(Ok(LabelOutcome::Ok)));
                    let _ = cx.update(|window, cx| {
                        Toasts::push(
                            window,
                            cx,
                            if ok {
                                Toast::success(m::mail_toast_labels_updated())
                            } else {
                                Toast::error(m::mail_reader_labels_failed())
                            },
                        );
                    });
                })
                .detach();
            }
            None => {}
        }
    }
}

fn sel_strip(theme: Theme, busy: bool, text: String, action: Option<Link>) -> AnyElement {
    let c = |t| theme.color(t);
    div()
        .id("mail-selection-strip")
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap_x(px(10.0))
        .gap_y(px(4.0))
        .px(px(16.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(c(ColorToken::BorderSoft))
        .bg(c(ColorToken::BgRaised))
        .font_family(FONT_SANS.name)
        .text_size(px(12.5 * FONT_SANS.size_adjust))
        .text_color(c(ColorToken::FgMuted))
        .role(Role::Status)
        .when(busy, |el| {
            el.child(Spinner::new("mail-job-spin", 12.0, c(ColorToken::Primary)))
        })
        .child(
            div()
                .min_w_0()
                .child(gpui_kit::Text::new("text".into(), text.into())),
        )
        .children(action)
        .a11y_state(false, false)
        .live(accesskit::Live::Polite)
        .into_any_element()
}

impl MessageList {
    pub fn selection_strip(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let this = cx.entity().downgrade();
        if let Some(job) = &self.job {
            let counts = (job.done, job.total);
            let text = match job.verb {
                JobVerb::Archiving => m::mail_job_archiving(counts.0, counts.1),
                JobVerb::Labelling => m::mail_job_labelling(counts.0, counts.1),
                JobVerb::Moving => m::mail_job_moving(counts.0, counts.1),
            };
            let stop = Link::new("mail-job-stop", m::mail_job_stop())
                .disabled(job.stopping)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |l, cx| l.stop_job(cx)).ok();
                });
            return Some(sel_strip(theme, true, text, Some(stop)));
        }
        if let Some(found) = self.selection.matching() {
            let text = m::mail_selection_all_matching(found.count.units, self.view_name(cx));
            let clear = Link::new("mail-selection-clear", m::mail_list_clear_selection())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |l, cx| l.clear_selection(cx)).ok();
                });
            return Some(sel_strip(theme, false, text, Some(clear)));
        }
        let view = self.view_name(cx);
        let loaded = self.selection.len() as u64;
        let action = match self.matching_offer(window, cx)? {
            Count::Failed => None,
            Count::Counting => Some(
                Link::new("mail-selection-counting", m::mail_selection_counting())
                    .disabled(true)
                    .theme(theme),
            ),
            Count::Ready(count) => Some(
                Link::new(
                    "mail-selection-matching",
                    m::mail_selection_select_matching(count.units, view),
                )
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |l, cx| l.select_matching(cx)).ok();
                }),
            ),
        };
        Some(sel_strip(
            theme,
            false,
            m::mail_selection_loaded_all(loaded),
            action,
        ))
    }
}
