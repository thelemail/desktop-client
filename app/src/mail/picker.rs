use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Toggled, Window, div,
};
use thelemail_core::Core;
use thelemail_core::account::{self, settings::RecentKind};
use thelemail_core::collections::picker::{
    CheckState, label_changes, next_check_state, search_entries,
};
use thelemail_core::collections::tree::CollectionEntry;
use thelemail_core::mailbox::{MoveTarget, SystemFolder};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::{FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::overlay::Dismiss;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_CONTROL};

use crate::mail::folders;
use crate::mail::names::Names;
use crate::services::Services;

const RECENT_LIMIT: usize = 5;
const PAGE: usize = 8;
pub const WIDTH: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Move,
    Label,
}

#[derive(Debug, Clone, Default)]
pub struct Setup {
    pub initial: HashMap<String, CheckState>,
    pub current_folder: Option<String>,
    pub hide_inbox: bool,
    pub hide_archive: bool,
    pub scope: Option<String>,
    pub future: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    Move(MoveTarget),
    LabelArchive(String),
    Labels {
        add: Vec<String>,
        remove: Vec<String>,
    },
}

#[derive(Clone)]
enum Pick {
    System(MoveTarget),
    Folder(String),
    LabelArchive(String),
    Toggle(String),
}

fn spoken(row: &Row) -> String {
    match &row.path {
        Some(path) => format!("{}, {path}", row.title),
        None => row.title.clone(),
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

pub struct CollectionPicker {
    pub kind: Kind,
    account_id: String,
    setup: Setup,
    search: Entity<InputState>,
    cursor: usize,
    staged: Vec<(String, CheckState)>,
    cancelled: bool,
    done: bool,
    focused: bool,
    names: Rc<Names>,
    _events: Subscription,
}

impl EventEmitter<Picked> for CollectionPicker {}

pub fn step(cursor: usize, count: usize, key: &str) -> Option<usize> {
    let last = count.checked_sub(1)?;
    Some(match key {
        "down" if cursor >= last => 0,
        "down" => cursor + 1,
        "up" if cursor == 0 => last,
        "up" => cursor - 1,
        "pagedown" => (cursor + PAGE).min(last),
        "pageup" => cursor.saturating_sub(PAGE),
        _ => return None,
    })
}

fn parent_path(e: &CollectionEntry) -> Option<String> {
    (e.depth > 0).then(|| e.path[..e.path.len().saturating_sub(e.node.name.len() + 3)].to_owned())
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

impl CollectionPicker {
    pub fn new(
        kind: Kind,
        account_id: String,
        setup: Setup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(match kind {
                Kind::Label => m::mail_list_labels(),
                Kind::Move => m::mail_reader_move_to(),
            })
        });
        let events = cx.subscribe_in(
            &search,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.cursor = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { secondary, .. } => this.enter(*secondary, window, cx),
                _ => {}
            },
        );
        let names = Rc::new(Names::of(&core(cx), &account_id));
        Self {
            kind,
            staged: setup.initial.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            setup,
            account_id,
            search,
            cursor: 0,
            cancelled: false,
            done: false,
            focused: false,
            names,
            _events: events,
        }
    }

    pub fn dismissed(&mut self, cx: &mut Context<Self>) -> Option<Picked> {
        if self.kind != Kind::Label || self.cancelled || self.done {
            return None;
        }
        self.done = true;
        let (add, remove) = self.changes();
        if add.is_empty() && remove.is_empty() {
            return None;
        }
        if !add.is_empty() {
            self.remember(RecentKind::Labels, add.clone(), cx);
        }
        Some(Picked::Labels { add, remove })
    }

    fn changes(&self) -> (Vec<String>, Vec<String>) {
        let changes = label_changes(&self.setup.initial, &self.staged);
        (changes.add, changes.remove)
    }

    fn sections(&self, cx: &App) -> Vec<Section> {
        let query = self.search.read(cx).value().to_string();
        let q = query.trim().to_owned();
        let staged: HashMap<String, CheckState> = self.staged.iter().cloned().collect();
        let recents = core(cx)
            .account()
            .settings(&self.account_id)
            .data()
            .map(|s| s.mail_recents.clone())
            .unwrap_or_default();
        let names = &self.names;
        let folders: Vec<&CollectionEntry> = names
            .folders
            .iter()
            .filter(|f| !f.node.sealed && Some(&f.node.id) != self.setup.current_folder.as_ref())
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
        match self.kind {
            Kind::Move => {
                let mut system: Vec<(MoveTarget, &'static str, IconName)> = Vec::new();
                if !self.setup.hide_inbox {
                    system.push((
                        MoveTarget::Inbox,
                        folders::name(SystemFolder::Inbox),
                        IconName::Inbox,
                    ));
                }
                if !self.setup.hide_archive {
                    system.push((
                        MoveTarget::Archive,
                        folders::name(SystemFolder::Archive),
                        IconName::BoxArchive,
                    ));
                }
                let system_row =
                    |prefix: &str, (target, name, icon): &(MoveTarget, &'static str, IconName)| {
                        Row {
                            key: format!("{prefix}:{name}"),
                            title: (*name).to_owned(),
                            path: None,
                            depth: 0,
                            icon: Some(*icon),
                            color: None,
                            check: None,
                            pick: Pick::System(target.clone()),
                        }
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
            Kind::Label => {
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
        }
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        self.sections(cx).into_iter().flat_map(|s| s.rows).collect()
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.rows(cx).len();
        let Some(next) = step(self.cursor, count, event.keystroke.key.as_str()) else {
            return;
        };
        self.cursor = next;
        cx.stop_propagation();
        window.prevent_default();
        if let Some(row) = self.rows(cx).into_iter().nth(next) {
            thelemail_ui::overlay::announce(window, cx, spoken(&row));
        }
        cx.notify();
    }

    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |s, cx| s.set_value("", window, cx));
            self.cursor = 0;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        self.cancelled = true;
        cx.propagate();
    }

    fn enter(&mut self, secondary: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind == Kind::Label && secondary {
            self.apply(cx);
            return;
        }
        let rows = self.rows(cx);
        if let Some(row) = rows.into_iter().nth(self.cursor) {
            self.pick(row.pick, window, cx);
        }
    }

    fn pick(&mut self, pick: Pick, _window: &mut Window, cx: &mut Context<Self>) {
        match pick {
            Pick::Toggle(id) => {
                let initial = self
                    .setup
                    .initial
                    .get(&id)
                    .copied()
                    .unwrap_or(CheckState::Off);
                match self.staged.iter_mut().find(|(k, _)| *k == id) {
                    Some((_, state)) => *state = next_check_state(*state, initial),
                    None => self
                        .staged
                        .push((id, next_check_state(CheckState::Off, initial))),
                }
                cx.notify();
            }
            Pick::System(to) => self.finish(Picked::Move(to), cx),
            Pick::Folder(id) => {
                self.remember(RecentKind::Move, vec![id.clone()], cx);
                self.finish(Picked::Move(MoveTarget::Folder(id)), cx);
            }
            Pick::LabelArchive(id) => {
                self.remember(RecentKind::Labels, vec![id.clone()], cx);
                self.finish(Picked::LabelArchive(id), cx);
            }
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let (add, remove) = self.changes();
        if add.is_empty() && remove.is_empty() {
            self.done = true;
            return;
        }
        if !add.is_empty() {
            self.remember(RecentKind::Labels, add.clone(), cx);
        }
        self.finish(Picked::Labels { add, remove }, cx);
    }

    fn finish(&mut self, picked: Picked, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        self.done = true;
        cx.emit(picked);
    }

    fn remember(&self, kind: RecentKind, used: Vec<String>, cx: &Context<Self>) {
        let core = core(cx);
        let account = self.account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { account::record_recents(&core, &account, kind, &used) });
    }
}

impl Render for CollectionPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused {
            self.focused = true;
            let search = self.search.clone();
            window.defer(cx, move |window, cx| {
                search.update(cx, |s, cx| s.focus(window, cx));
            });
        }
        let theme: Theme = *cx.tokens();
        let kind = self.kind;
        let search = self.search.clone();
        let cursor = self.cursor;
        let sections = self.sections(cx);
        let c = |t| theme.color(t);
        let this = cx.entity().downgrade();
        let mut index = 0usize;
        let mut list = div()
            .id("picker-rows")
            .role(Role::ListBox)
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
                        .text_color(c(ColorToken::FgMuted))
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
                let hover = this.clone();
                let at = index;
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
                            ElementId::Name("picker-row".into()).into(),
                            SharedString::from(row.key.clone()),
                        ))
                        .role(Role::ListBoxOption)
                        .aria_label(spoken(&row))
                        .aria_selected(active)
                        .when(active, |el| el.aria_active_descendant())
                        .when_some(row.check, |el, state| {
                            el.aria_toggled(match state {
                                CheckState::On => Toggled::True,
                                CheckState::Mixed => Toggled::Mixed,
                                CheckState::Off => Toggled::False,
                            })
                        })
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(30.0))
                        .pl(px(8.0 + 14.0 * row.depth as f32))
                        .pr(px(8.0))
                        .rounded(px(RADIUS_CONTROL))
                        .cursor_pointer()
                        .when(active, |el| el.bg(c(ColorToken::GhostHover)))
                        .on_hover(move |hovered, _, cx| {
                            if *hovered {
                                hover
                                    .update(cx, |p, cx| {
                                        if p.cursor != at {
                                            p.cursor = at;
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                            }
                        })
                        .on_click(move |_, window, cx| {
                            let pick = pick.clone();
                            this.update(cx, |p, cx| p.pick(pick, window, cx)).ok();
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
                                    .text_color(c(ColorToken::FgMuted))
                                    .child(path),
                            )
                        }),
                );
                index += 1;
            }
        }
        let loaded = core(cx).collections().is_loaded(&self.account_id);
        let searching = !search.read(cx).value().trim().is_empty();
        let (add, remove) = self.changes();
        let changed = !add.is_empty() || !remove.is_empty();
        let note = |text: String| {
            div()
                .px(px(8.0))
                .font_family(FONT_SANS.name)
                .text_size(px(12.0))
                .text_color(c(ColorToken::FgMuted))
                .child(text)
        };
        let scope = self.setup.scope.clone();
        let future = kind == Kind::Label && self.setup.future;
        let keys = this.clone();
        let escape = this.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .capture_key_down(move |event, window, cx| {
                keys.update(cx, |p, cx| p.key(event, window, cx)).ok();
            })
            .on_action(move |_: &Dismiss, window, cx| {
                escape.update(cx, |p, cx| p.escape(window, cx)).ok();
            })
            .when_some(scope, |el, scope| el.child(note(scope)))
            .child(
                TextField::new("picker-search", &search)
                    .size(FieldSize::Sm)
                    .theme(theme),
            )
            .when(any, |el| el.child(list))
            .when(!any && !loaded, |el| {
                el.child(
                    LoadState::loading("picker-loading", m::mail_list_labels())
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
            .when(future, |el| el.child(note(m::mail_scope_future().into())))
            .when(kind == Kind::Label, |el| {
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
                            Button::new("picker-apply")
                                .primary()
                                .size(Size::Sm)
                                .label(m::mail_picker_apply())
                                .shortcut("⌘↵")
                                .disabled(!changed)
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    apply.update(cx, |p, cx| p.apply(cx)).ok();
                                }),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows_wrap_and_pages_stop_at_the_ends() {
        assert_eq!(step(0, 5, "up"), Some(4));
        assert_eq!(step(4, 5, "down"), Some(0));
        assert_eq!(step(1, 5, "down"), Some(2));
        assert_eq!(step(1, 20, "pagedown"), Some(9));
        assert_eq!(step(15, 20, "pagedown"), Some(19));
        assert_eq!(step(3, 20, "pageup"), Some(0));
        assert_eq!(step(0, 0, "down"), None);
        assert_eq!(step(0, 5, "left"), None);
    }
}
