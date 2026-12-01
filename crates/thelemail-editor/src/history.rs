use std::time::{Duration, Instant};

use crate::editor::Selection;
use crate::step::Step;

const GROUP_DELAY: Duration = Duration::from_millis(500);
const DEPTH: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Deleting,
    Other,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub forward: Vec<Step>,
    pub inverse: Vec<Step>,
    pub before: Selection,
    pub after: Selection,
    pub kind: EditKind,
    pub at: Instant,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    sealed: bool,
}

impl History {
    pub fn record(&mut self, entry: Entry) {
        self.redo.clear();
        let joins = !self.sealed
            && entry.kind != EditKind::Other
            && self.undo.last().is_some_and(|last| {
                last.kind == entry.kind
                    && last.after == entry.before
                    && entry.at.saturating_duration_since(last.at) < GROUP_DELAY
            });
        self.sealed = false;
        if joins && let Some(last) = self.undo.last_mut() {
            last.forward.extend(entry.forward);
            last.inverse.extend(entry.inverse);
            last.after = entry.after;
            last.at = entry.at;
            return;
        }
        self.undo.push(entry);
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(crate) fn take_undo(&mut self) -> Option<Entry> {
        self.sealed = true;
        self.undo.pop()
    }

    pub(crate) fn take_redo(&mut self) -> Option<Entry> {
        self.sealed = true;
        self.redo.pop()
    }

    pub(crate) fn push_undo(&mut self, entry: Entry) {
        self.undo.push(entry);
    }

    pub(crate) fn push_redo(&mut self, entry: Entry) {
        self.redo.push(entry);
    }
}
