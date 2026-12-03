use std::future::Future;

use gpui_kit::{AppContext, Context, Window};
use thelemail_core::api::collections::{CollectionKind, Destination};
use thelemail_core::collections::ops::{self, CollectionError, Edit};
use thelemail_core::collections::tree::{CollectionEntry, Drop, move_among_siblings, sibling_ids};
use thelemail_i18n::m;
use thelemail_ui::overlay::{Toast, Toasts};

use super::create::{CreateEvent, CreateForm};
use super::dialogs::{DeleteDialog, DialogEvent, EditDialog, MoveDialog};
use super::text::error_text;
use super::{CollectionsPane, Creating, Dialog, Sec};
use crate::router::{MailFolder, SystemFolder};
use crate::services::Services;

impl CollectionsPane {
    fn act<T: Send + 'static>(
        &mut self,
        kind: CollectionKind,
        fallback: &'static str,
        work: impl Future<Output = Result<T, CollectionError>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let job = cx.global::<Services>().runtime().spawn(work);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = job.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(value) => done(this, value, window, cx),
                Err(err) => {
                    Toasts::push(window, cx, Toast::error(error_text(&err, &kind, fallback)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn set_favorite(
        &mut self,
        entry: &CollectionEntry,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = cx.global::<Services>().core().clone();
        let account = self.account_id.clone();
        let id = entry.node.id.clone();
        self.act(
            entry.node.kind.clone(),
            m::mail_collection_favorite_failed(),
            async move { ops::set_favorite(&core, &account, &id, favorite).await },
            window,
            cx,
            |_, (), _, _| {},
        );
    }

    pub(super) fn recolor(
        &mut self,
        entry: &CollectionEntry,
        color: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = cx.global::<Services>().core().clone();
        let account = self.account_id.clone();
        let id = entry.node.id.clone();
        let change = Edit {
            color: Some(color),
            ..Edit::default()
        };
        self.act(
            entry.node.kind.clone(),
            m::mail_collection_update_failed(),
            async move { ops::edit(&core, &account, &id, change).await },
            window,
            cx,
            |_, (), _, _| {},
        );
    }

    pub(super) fn shift(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        delta: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model(cx);
        let all = model.full(&entry.node.kind);
        let ids = sibling_ids(all, &entry.node.id);
        let Some(at) = ids.iter().position(|id| *id == entry.node.id) else {
            return;
        };
        let to = at as i64 + delta;
        if to < 0 || to >= ids.len() as i64 {
            return;
        }
        let order = move_among_siblings(&ids, &entry.node.id, to);
        let moved = m::mail_sidebar_moved(&entry.node.name, to + 1, ids.len());
        self.reorder(sec, entry, order, Some(moved), window, cx);
    }

    pub(super) fn reorder(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        order: Vec<String>,
        announce: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = cx.global::<Services>().core().clone();
        let account = self.account_id.clone();
        let kind = entry.node.kind.clone();
        let id = entry.node.id.clone();
        let parent = entry.node.parent_id.clone();
        self.settle(&id);
        self.focus_row(sec, &id, window, cx);
        self.act(
            kind.clone(),
            m::mail_collection_reorder_failed(),
            async move { ops::reorder(&core, &account, kind, parent, &order).await },
            window,
            cx,
            move |this, (), _, cx| {
                if let Some(text) = announce {
                    this.announce(text, cx);
                }
            },
        );
    }

    pub(super) fn apply_drop(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        drop: Drop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match drop {
            Drop::Reorder { ids, .. } => {
                let total = ids.len();
                let at = ids.iter().position(|id| *id == entry.node.id).unwrap_or(0);
                let moved = m::mail_sidebar_moved(&entry.node.name, at + 1, total);
                self.reorder(sec, entry, ids, Some(moved), window, cx);
            }
            Drop::Move { parent_id, index } => {
                if let Some(parent) = parent_id.clone() {
                    self.set_expanded(&[parent], true, cx);
                }
                let core = cx.global::<Services>().core().clone();
                let account = self.account_id.clone();
                let id = entry.node.id.clone();
                self.settle(&id);
                self.act(
                    entry.node.kind.clone(),
                    m::mail_collection_update_failed(),
                    async move { ops::move_to(&core, &account, &id, parent_id, index).await },
                    window,
                    cx,
                    |_, (), _, _| {},
                );
            }
        }
    }

    pub(super) fn open_dialog(
        &mut self,
        which: DialogKind,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.account_id.clone();
        let entry = entry.clone();
        let dialog = match which {
            DialogKind::Edit => {
                let view = cx.new(|cx| EditDialog::new(account, entry, window, cx));
                self.dialog_subs = vec![cx.subscribe_in(&view, window, Self::dialog_event)];
                Dialog::Edit(view)
            }
            DialogKind::Move => {
                let view = cx.new(|cx| MoveDialog::new(account, entry, window, cx));
                self.dialog_subs = vec![cx.subscribe_in(&view, window, Self::dialog_event)];
                Dialog::Move(view)
            }
            DialogKind::Delete => {
                let view = cx.new(|cx| DeleteDialog::new(account, entry, window, cx));
                self.dialog_subs = vec![cx.subscribe_in(&view, window, Self::dialog_event)];
                Dialog::Delete(view)
            }
        };
        self.dialog = Some(dialog);
        cx.notify();
    }

    fn dialog_event<E>(
        &mut self,
        _: &gpui_kit::Entity<E>,
        event: &DialogEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DialogEvent::Closed => {
                self.dialog_closed(window, cx);
                cx.notify();
            }
            DialogEvent::Deleted {
                id,
                kind,
                name,
                destination,
            } => {
                let text = match kind {
                    CollectionKind::Label => m::mail_collection_label_deleted(name),
                    _ => m::mail_collection_folder_deleted(name),
                };
                Toasts::push(window, cx, Toast::success(text));
                let model = self.model(cx);
                let active = model
                    .active
                    .as_ref()
                    .is_some_and(|(k, a)| k == kind && a == id);
                if active {
                    let folder = match destination {
                        Some(Destination::Folder(folder)) => MailFolder::Folder(folder.clone()),
                        Some(Destination::Archive) => MailFolder::System(SystemFolder::Archive),
                        _ => MailFolder::INBOX,
                    };
                    self.shell
                        .update(cx, |shell, cx| shell.open_folder(folder, cx))
                        .ok();
                }
            }
        }
    }

    pub(super) fn start_create(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.account_id.clone();
        let kind = entry.node.kind.clone();
        let parent = Some(entry.node.id.clone());
        let form = cx.new(|cx| CreateForm::new(account, kind, parent, window, cx));
        let sub = cx.subscribe_in(&form, window, |this, _, event: &CreateEvent, window, cx| {
            let CreateEvent::Created { id, parent } = event;
            let anchor = this.creating.as_ref().map(|c| c.sec);
            this.creating = None;
            if let Some(parent) = parent.clone() {
                this.set_expanded(&[parent], true, cx);
            }
            let model = this.model(cx);
            if let Some(created) = model.all().find(|e| e.node.id == *id).cloned() {
                this.announce(created.path.clone(), cx);
                let sec = match (anchor, &created.node.kind) {
                    (_, CollectionKind::Label) => Sec::Labels,
                    _ => Sec::Folders,
                };
                this.settle(id);
                this.focus_row(sec, id, window, cx);
            }
            cx.notify();
        });
        self.creating = Some(Creating {
            sec,
            row: entry.node.id.clone(),
            form,
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn cancel_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(creating) = self.creating.take() {
            self.focus_row(creating.sec, &creating.row, window, cx);
        }
        cx.notify();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogKind {
    Edit,
    Move,
    Delete,
}
