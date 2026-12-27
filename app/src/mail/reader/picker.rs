use std::collections::{BTreeMap, HashMap};

use gpui_kit::{AppContext, Context, Entity, Subscription, Window};
use thelemail_core::collections::picker::{CheckState, LabelTally, label_states_from_tallies};
use thelemail_core::mailbox::{MailFolder, SystemFolder};

use super::actions;
use super::snooze::Draft;
use super::{Reader, ThreadState};
use crate::mail::picker::{CollectionPicker, Kind, Picked, Setup};

pub use crate::mail::picker::WIDTH;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Move,
    Label,
    Snooze,
}

pub struct Picker {
    pub kind: PickerKind,
    pub target: String,
    pub collection: Option<Entity<CollectionPicker>>,
    pub snooze: Draft,
    closed: bool,
    _events: Option<Subscription>,
}

impl Reader {
    pub fn open_picker(
        &mut self,
        kind: PickerKind,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::lifecycle::grace::blocked(&self.account_id, window, cx) {
            return;
        }
        let Some(open) = &self.open else {
            return;
        };
        let entry = target.as_ref().is_some_and(|t| *t != open.id);
        let target = target.unwrap_or_else(|| open.id.clone());
        if self.picker_open(kind, &target) {
            self.close_picker(window, cx);
            return;
        }
        let row_folder = open
            .row
            .as_ref()
            .map(|r| r.folder.clone())
            .unwrap_or(MailFolder::INBOX);
        let collection = match kind {
            PickerKind::Snooze => None,
            PickerKind::Move | PickerKind::Label => {
                let setup = Setup {
                    initial: if kind == PickerKind::Label {
                        self.initial_labels(&target, entry)
                    } else {
                        HashMap::new()
                    },
                    current_folder: match &row_folder {
                        MailFolder::Folder(id) => Some(id.clone()),
                        _ => None,
                    },
                    hide_inbox: row_folder.is(SystemFolder::Inbox),
                    hide_archive: row_folder.is(SystemFolder::Archive),
                    scope: None,
                    future: false,
                };
                let account = self.account_id.clone();
                let picker_kind = if kind == PickerKind::Label {
                    Kind::Label
                } else {
                    Kind::Move
                };
                Some(cx.new(|cx| CollectionPicker::new(picker_kind, account, setup, window, cx)))
            }
        };
        let events = collection.as_ref().map(|entity| {
            cx.subscribe_in(entity, window, |this, _, picked: &Picked, window, cx| {
                let Some((target, _)) = this.finish_picker() else {
                    return;
                };
                this.picked(target, picked.clone(), window, cx);
            })
        });
        self.picker = Some(Picker {
            kind,
            target,
            collection,
            snooze: Draft::default(),
            closed: false,
            _events: events,
        });
        cx.notify();
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, collection)) = self.finish_picker() else {
            return;
        };
        if let Some(entity) = &collection
            && let Some(picked) = entity.update(cx, |p, cx| p.dismissed(cx))
        {
            self.picked(target, picked, window, cx);
        }
        cx.notify();
    }

    pub fn finish_picker(&mut self) -> Option<(String, Option<Entity<CollectionPicker>>)> {
        let picker = self.picker.as_mut().filter(|p| !p.closed)?;
        picker.closed = true;
        Some((picker.target.clone(), picker.collection.clone()))
    }

    pub fn picker_open(&self, kind: PickerKind, target: &str) -> bool {
        self.picker_shown(kind, target) && self.picker.as_ref().is_some_and(|p| !p.closed)
    }

    pub fn picker_shown(&self, kind: PickerKind, target: &str) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.target == target)
    }

    fn picked(
        &mut self,
        target: String,
        picked: Picked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match picked {
            Picked::Move(to) => actions::move_to(self, &target, to, window, cx),
            Picked::LabelArchive(id) => {
                actions::label(self, vec![target], vec![id], Vec::new(), true, window, cx)
            }
            Picked::Labels { add, remove } => {
                actions::label(self, vec![target], add, remove, false, window, cx)
            }
        }
        cx.notify();
    }

    fn initial_labels(&self, target: &str, entry: bool) -> HashMap<String, CheckState> {
        let Some(open) = &self.open else {
            return HashMap::new();
        };
        let tallies: Vec<LabelTally> = match (&open.thread, entry) {
            (ThreadState::Ready(view), false) if view.entries.len() > 1 => {
                let members: Vec<_> = view
                    .entries
                    .iter()
                    .filter(|e| {
                        !matches!(
                            e.row.folder,
                            MailFolder::System(SystemFolder::Trash | SystemFolder::Spam)
                        )
                    })
                    .collect();
                let mut counts = BTreeMap::new();
                for e in &members {
                    for l in &e.row.labels {
                        *counts.entry(l.clone()).or_insert(0u64) += 1;
                    }
                }
                vec![LabelTally {
                    counts,
                    total: members.len().max(1) as u64,
                }]
            }
            (ThreadState::Ready(view), true) => view
                .entries
                .iter()
                .find(|e| e.row.id == target)
                .map(|e| vec![LabelTally::of(&e.row.labels)])
                .unwrap_or_default(),
            _ => open
                .row
                .as_ref()
                .map(|r| vec![LabelTally::of(&r.labels)])
                .unwrap_or_default(),
        };
        label_states_from_tallies(&tallies)
    }
}
