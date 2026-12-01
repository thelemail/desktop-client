use std::collections::HashMap;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext, Context, ElementId, Entity, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, px,
};
use thelemail_core::account::{self, settings::RecentKind};
use thelemail_core::collections::picker::{
    CheckState, LabelTally, label_changes, label_states_from_tallies, next_check_state,
    search_entries,
};
use thelemail_core::collections::tree::CollectionEntry;
use thelemail_core::mailbox::{MailFolder, SystemFolder};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};

use super::actions::{self, MoveTo};
use super::snooze::Draft;
use super::{Reader, ThreadState};
use crate::mail::folders;
use crate::services::Services;

const RECENT_LIMIT: usize = 5;
const PAGE: usize = 8;
pub const WIDTH: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerKind {
    Move,
    Label,
    Snooze,
}

pub struct Picker {
    pub kind: PickerKind,
    pub target: String,
    pub search: Entity<InputState>,
    pub cursor: usize,
    pub initial: HashMap<String, CheckState>,
    pub staged: Vec<(String, CheckState)>,
    pub snooze: Draft,
    _events: Subscription,
}

#[derive(Clone)]
enum Pick {
    System(MoveTo),
    Folder(String),
    LabelArchive(String),
    Toggle(String),
}

impl Clone for MoveTo {
    fn clone(&self) -> Self {
        match self {
            Self::Inbox => Self::Inbox,
            Self::Archive => Self::Archive,
            Self::Folder(id) => Self::Folder(id.clone()),
        }
    }
}

struct Row {
    key: String,
    title: String,
    path: Option<String>,
    depth: usize,
    icon: Option<IconName>,
    color: Option<ColorToken>,
    check: Option<CheckState>,
    pick: Pick,
}

struct Section {
    title: Option<SharedString>,
    rows: Vec<Row>,
}

fn parent_path(e: &CollectionEntry) -> Option<String> {
    (e.depth > 0).then(|| e.path[..e.path.len().saturating_sub(e.node.name.len() + 3)].to_owned())
}

impl Reader {
    pub fn open_picker(
        &mut self,
        kind: PickerKind,
        target: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &self.open else {
            return;
        };
        let entry = target.as_ref().is_some_and(|t| *t != open.id);
        let target = target.unwrap_or_else(|| open.id.clone());
        if self
            .picker
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.target == target)
        {
            self.picker = None;
            cx.notify();
            return;
        }
        let initial = if kind == PickerKind::Label {
            self.initial_labels(&target, entry)
        } else {
            HashMap::new()
        };
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match kind {
                PickerKind::Label => m::mail_list_labels(),
                _ => m::mail_reader_move_to(),
            })
        });
        let events = cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if let Some(p) = this.picker.as_mut() {
                        p.cursor = 0;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, .. } => {
                    this.picker_enter(*secondary, window, cx)
                }
                _ => {}
            },
        );
        if kind != PickerKind::Snooze {
            search.update(cx, |s, cx| s.focus(window, cx));
        }
        self.picker = Some(Picker {
            kind,
            target,
            search,
            cursor: 0,
            staged: initial.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            initial,
            snooze: Draft::default(),
            _events: events,
        });
        cx.notify();
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            cx.notify();
        }
    }

    pub fn picker_open(&self, kind: PickerKind, target: &str) -> bool {
        self.picker
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.target == target)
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
                let mut counts = std::collections::BTreeMap::new();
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

    fn picker_sections(&mut self, cx: &Context<Self>) -> Vec<Section> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        let kind = picker.kind;
        let query = picker.search.read(cx).value().to_string();
        let q = query.trim().to_owned();
        let staged: HashMap<String, CheckState> = picker.staged.iter().cloned().collect();
        let row_folder = self
            .open
            .as_ref()
            .and_then(|o| o.row.as_ref())
            .map(|r| r.folder.clone())
            .unwrap_or(MailFolder::INBOX);
        let recents = self
            .settings(cx)
            .map(|s| s.mail_recents)
            .unwrap_or_default();
        let names = self.names(cx);
        let current_folder = match &row_folder {
            MailFolder::Folder(id) => Some(id.clone()),
            _ => None,
        };
        let folders: Vec<&CollectionEntry> = names
            .folders
            .iter()
            .filter(|f| !f.node.sealed && Some(&f.node.id) != current_folder.as_ref())
            .collect();
        let labels: Vec<&CollectionEntry> =
            names.labels.iter().filter(|l| !l.node.sealed).collect();
        let folder_row = |prefix: &str, e: &CollectionEntry, tree: bool| Row {
            key: format!("{prefix}:{}", e.node.id),
            title: e.node.name.clone(),
            path: if tree { None } else { parent_path(e) },
            depth: if tree { e.depth } else { 0 },
            icon: Some(IconName::Folder),
            color: e.node.color.as_deref().map(|c| collection_color(Some(c))),
            check: None,
            pick: Pick::Folder(e.node.id.clone()),
        };
        let label_row = |prefix: &str, e: &CollectionEntry, tree: bool, toggle: bool| Row {
            key: format!("{prefix}:{}", e.node.id),
            title: e.node.name.clone(),
            path: if tree { None } else { parent_path(e) },
            depth: if tree { e.depth } else { 0 },
            icon: None,
            color: Some(collection_color(e.node.color.as_deref())),
            check: toggle.then(|| staged.get(&e.node.id).copied().unwrap_or(CheckState::Off)),
            pick: if toggle {
                Pick::Toggle(e.node.id.clone())
            } else {
                Pick::LabelArchive(e.node.id.clone())
            },
        };
        match kind {
            PickerKind::Move => {
                let mut system: Vec<(MoveTo, &'static str, IconName)> = Vec::new();
                if !row_folder.is(SystemFolder::Inbox) {
                    system.push((
                        MoveTo::Inbox,
                        folders::name(SystemFolder::Inbox),
                        IconName::Inbox,
                    ));
                }
                if !row_folder.is(SystemFolder::Archive) {
                    system.push((
                        MoveTo::Archive,
                        folders::name(SystemFolder::Archive),
                        IconName::BoxArchive,
                    ));
                }
                let system_row =
                    |prefix: &str, (target, name, icon): &(MoveTo, &'static str, IconName)| Row {
                        key: format!("{prefix}:{name}"),
                        title: (*name).to_owned(),
                        path: None,
                        depth: 0,
                        icon: Some(*icon),
                        color: None,
                        check: None,
                        pick: Pick::System(target.clone()),
                    };
                if !q.is_empty() {
                    let lower = q.to_lowercase();
                    let owned: Vec<CollectionEntry> =
                        folders.iter().map(|e| (*e).clone()).collect();
                    let owned_labels: Vec<CollectionEntry> =
                        labels.iter().map(|e| (*e).clone()).collect();
                    let mut matches: Vec<Row> = system
                        .iter()
                        .filter(|t| t.1.to_lowercase().contains(&lower))
                        .map(|t| system_row("sys", t))
                        .collect();
                    matches.extend(
                        search_entries(&owned, &q)
                            .into_iter()
                            .map(|e| folder_row("folder", e, false)),
                    );
                    return vec![
                        Section {
                            title: None,
                            rows: matches,
                        },
                        Section {
                            title: Some(m::mail_reader_label_and_archive().into()),
                            rows: search_entries(&owned_labels, &q)
                                .into_iter()
                                .map(|e| label_row("la", e, false, false))
                                .collect(),
                        },
                    ];
                }
                let recent: Vec<Row> = recents
                    .of(RecentKind::Move)
                    .iter()
                    .filter_map(|id| {
                        folders
                            .iter()
                            .find(|f| f.node.id == *id)
                            .map(|f| folder_row("recent", f, false))
                    })
                    .take(RECENT_LIMIT)
                    .collect();
                vec![
                    Section {
                        title: Some(m::mail_picker_recent().into()),
                        rows: recent,
                    },
                    Section {
                        title: Some(m::mail_sidebar_favorites().into()),
                        rows: folders
                            .iter()
                            .filter(|f| f.node.favorite)
                            .map(|f| folder_row("fav", f, false))
                            .collect(),
                    },
                    Section {
                        title: Some(m::mail_reader_move_to().into()),
                        rows: system.iter().map(|t| system_row("sys", t)).collect(),
                    },
                    Section {
                        title: Some(m::mail_collection_folders().into()),
                        rows: folders
                            .iter()
                            .map(|f| folder_row("folder", f, true))
                            .collect(),
                    },
                    Section {
                        title: Some(m::mail_reader_label_and_archive().into()),
                        rows: labels
                            .iter()
                            .map(|l| label_row("la", l, true, false))
                            .collect(),
                    },
                ]
            }
            PickerKind::Label => {
                if !q.is_empty() {
                    let owned: Vec<CollectionEntry> = labels.iter().map(|e| (*e).clone()).collect();
                    return vec![Section {
                        title: None,
                        rows: search_entries(&owned, &q)
                            .into_iter()
                            .map(|e| label_row("match", e, false, true))
                            .collect(),
                    }];
                }
                let recent: Vec<Row> = recents
                    .of(RecentKind::Labels)
                    .iter()
                    .filter_map(|id| labels.iter().find(|l| l.node.id == *id))
                    .take(RECENT_LIMIT)
                    .map(|l| label_row("recent", l, false, true))
                    .collect();
                vec![
                    Section {
                        title: Some(m::mail_picker_recent().into()),
                        rows: recent,
                    },
                    Section {
                        title: Some(m::mail_sidebar_favorites().into()),
                        rows: labels
                            .iter()
                            .filter(|l| l.node.favorite)
                            .map(|l| label_row("fav", l, false, true))
                            .collect(),
                    },
                    Section {
                        title: Some(m::mail_list_labels().into()),
                        rows: labels
                            .iter()
                            .map(|l| label_row("all", l, true, true))
                            .collect(),
                    },
                ]
            }
            PickerKind::Snooze => Vec::new(),
        }
    }

    fn picker_rows(&mut self, cx: &Context<Self>) -> Vec<Row> {
        self.picker_sections(cx)
            .into_iter()
            .flat_map(|s| s.rows)
            .collect()
    }

    fn picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.picker_rows(cx).len();
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        if count == 0 {
            return;
        }
        let last = count - 1;
        let next = match event.keystroke.key.as_str() {
            "down" => (picker.cursor + 1).min(last),
            "up" => picker.cursor.saturating_sub(1),
            "pagedown" => (picker.cursor + PAGE).min(last),
            "pageup" => picker.cursor.saturating_sub(PAGE),
            _ => return,
        };
        picker.cursor = next;
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    fn picker_enter(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(kind) = self.picker.as_ref().map(|p| p.kind) else {
            return;
        };
        if kind == PickerKind::Label && secondary {
            self.apply_labels(false, window, cx);
            return;
        }
        let rows = self.picker_rows(cx);
        let cursor = self.picker.as_ref().map(|p| p.cursor).unwrap_or(0);
        if let Some(row) = rows.into_iter().nth(cursor) {
            self.pick(row.pick, window, cx);
        }
    }

    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.as_mut() else {
            return;
        };
        let target = picker.target.clone();
        match pick {
            Pick::Toggle(id) => {
                let initial = picker.initial.get(&id).copied().unwrap_or(CheckState::Off);
                match picker.staged.iter_mut().find(|(k, _)| *k == id) {
                    Some((_, state)) => *state = next_check_state(*state, initial),
                    None => picker
                        .staged
                        .push((id, next_check_state(CheckState::Off, initial))),
                }
                cx.notify();
            }
            Pick::System(to) => {
                self.picker = None;
                actions::move_to(self, &target, to, window, cx);
            }
            Pick::Folder(id) => {
                self.picker = None;
                self.remember(RecentKind::Move, &id, cx);
                actions::move_to(self, &target, MoveTo::Folder(id), window, cx);
            }
            Pick::LabelArchive(id) => {
                self.picker = None;
                self.remember(RecentKind::Labels, &id, cx);
                actions::label(self, vec![target], vec![id], Vec::new(), true, window, cx);
            }
        }
    }

    fn remember(&self, kind: RecentKind, id: &str, cx: &Context<Self>) {
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let used = vec![id.to_owned()];
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::record_recents(&core, &account, kind, &used) });
    }

    fn apply_labels(&mut self, archive: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        let changes = label_changes(&picker.initial, &picker.staged);
        cx.notify();
        if changes.add.is_empty() && changes.remove.is_empty() && !archive {
            return;
        }
        let used: Vec<String> = changes.add.clone();
        if !used.is_empty() {
            let core = Self::core(cx);
            let account = self.account_id.clone();
            cx.global::<Services>().runtime().spawn(async move {
                account::record_recents(&core, &account, RecentKind::Labels, &used)
            });
        }
        actions::label(
            self,
            vec![picker.target],
            changes.add,
            changes.remove,
            archive,
            window,
            cx,
        );
    }
}

pub fn content(reader: &mut Reader, theme: Theme, cx: &mut Context<Reader>) -> AnyElement {
    let Some(picker) = &reader.picker else {
        return div().into_any_element();
    };
    let kind = picker.kind;
    let search = picker.search.clone();
    let cursor = picker.cursor;
    let sections = reader.picker_sections(cx);
    let c = |t| theme.color(t);
    let this = cx.entity().downgrade();
    let mut index = 0usize;
    let mut list = div()
        .id("reader-picker-rows")
        .flex()
        .flex_col()
        .max_h(px(320.0))
        .overflow_y_scroll();
    let mut any = false;
    for (si, section) in sections.into_iter().enumerate() {
        if section.rows.is_empty() {
            continue;
        }
        any = true;
        if let Some(title) = section.title {
            list = list.child(
                div()
                    .font_family(FONT_SANS.name)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(ColorToken::FgFaint))
                    .px(px(8.0))
                    .pt(px(if si == 0 { 2.0 } else { 10.0 }))
                    .pb(px(4.0))
                    .child(title),
            );
        }
        for row in section.rows {
            let active = index == cursor;
            let pick = row.pick.clone();
            let this = this.clone();
            let lead: AnyElement = match (row.check, row.icon) {
                (Some(state), _) => Icon::hidden(match state {
                    CheckState::On => IconName::SquareCheck,
                    CheckState::Mixed => IconName::Minus,
                    CheckState::Off => IconName::Tag,
                })
                .size(13.0)
                .color(c(row.color.unwrap_or(ColorToken::FgMuted)))
                .into_any_element(),
                (None, Some(icon)) => Icon::hidden(icon)
                    .size(13.0)
                    .color(c(row.color.unwrap_or(ColorToken::FgMuted)))
                    .into_any_element(),
                (None, None) => div()
                    .size(px(8.0))
                    .rounded_full()
                    .bg(c(row.color.unwrap_or(ColorToken::FgFaint)))
                    .into_any_element(),
            };
            list = list.child(
                div()
                    .id(ElementId::NamedChild(
                        ElementId::Name("reader-picker-row".into()).into(),
                        SharedString::from(row.key.clone()),
                    ))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(30.0))
                    .pl(px(8.0 + 14.0 * row.depth as f32))
                    .pr(px(8.0))
                    .rounded(px(RADIUS_CONTROL))
                    .cursor_pointer()
                    .when(active, |el| el.bg(c(ColorToken::GhostHover)))
                    .hover(|s| s.bg(c(ColorToken::GhostHover)))
                    .on_click(move |_, window, cx| {
                        let pick = pick.clone();
                        this.update(cx, |r, cx| r.pick(pick, window, cx)).ok();
                    })
                    .child(div().w(px(14.0)).flex().justify_center().child(lead))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(FONT_SANS.name)
                            .text_size(px(13.0))
                            .text_color(c(ColorToken::Fg))
                            .child(row.title),
                    )
                    .when_some(row.path, |el, path| {
                        el.child(
                            div()
                                .flex_none()
                                .max_w(px(110.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(FONT_SANS.name)
                                .text_size(px(11.5))
                                .text_color(c(ColorToken::FgFaint))
                                .child(path),
                        )
                    }),
            );
            index += 1;
        }
    }
    let loaded = Reader::core(cx).collections().is_loaded(&reader.account_id);
    let searching = !search.read(cx).value().trim().is_empty();
    let this_key = this.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .capture_key_down(move |event, window, cx| {
            this_key
                .update(cx, |r, cx| r.picker_key(event, window, cx))
                .ok();
        })
        .child(
            TextField::new("reader-picker-search", &search)
                .size(FieldSize::Sm)
                .theme(theme),
        )
        .when(any, |el| el.child(list))
        .when(!any && !loaded, |el| {
            el.child(
                LoadState::loading("reader-picker-loading", m::mail_list_labels())
                    .rows(3)
                    .theme(theme),
            )
        })
        .when(!any && loaded && searching, |el| {
            el.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.5))
                    .text_color(c(ColorToken::FgMuted))
                    .child(m::mail_sidebar_find_empty()),
            )
        })
        .when(kind == PickerKind::Label, |el| {
            let apply = this.clone();
            el.child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(6.0))
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(c(ColorToken::BorderSoft))
                    .child(
                        Button::new("reader-picker-apply")
                            .primary()
                            .size(Size::Sm)
                            .label(m::mail_picker_apply())
                            .shortcut("⌘↵")
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                apply
                                    .update(cx, |r, cx| r.apply_labels(false, window, cx))
                                    .ok();
                            }),
                    ),
            )
        })
        .into_any_element()
}
