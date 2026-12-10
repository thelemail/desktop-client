use std::future::Future;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement as _,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement as _,
    Styled, Subscription, Text, Window, accesskit, div,
};
use thelemail_core::Core;
use thelemail_core::api::collections::{CollectionKind, Destination};
use thelemail_core::collections::ops::{self, CollectionError, Edit};
use thelemail_core::collections::rules::{
    NameProblem, ambiguous_names, fold_name, move_problem, name_problem,
};
use thelemail_core::collections::tree::{
    CollectionEntry, CollectionNode, child_ids, filter_entries, without_sealed,
};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{ColorSwatches, RadioGroup, RadioItem};
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::field::{FieldSize, SearchField, Select, SelectChanged, SelectOption, TextField};
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{ConfirmDialog, DialogField, prose};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::theme::ActiveTokens;

use super::text::{error_text, move_text, name_text, shown_color, swatches};
use crate::services::Services;

const FIND_AFTER: usize = 8;
const LIST_MAX: f32 = 380.0;
const MOVE_INDENT: f32 = 16.0;
const TOP: &str = "";

#[derive(Debug, Clone)]
pub enum DialogEvent {
    Closed,
    Deleted {
        id: String,
        kind: CollectionKind,
        name: String,
        destination: Option<Destination>,
    },
}

pub fn nodes(core: &Core, account_id: &str, kind: &CollectionKind) -> Vec<CollectionNode> {
    entries(core, account_id, kind)
        .into_iter()
        .map(|e| e.node)
        .collect()
}

pub fn entries(core: &Core, account_id: &str, kind: &CollectionKind) -> Vec<CollectionEntry> {
    core.collections()
        .entries(account_id, kind.clone())
        .unwrap_or_default()
}

fn core(cx: &App) -> Arc<Core> {
    cx.global::<Services>().core().clone()
}

fn is_folder(kind: &CollectionKind) -> bool {
    *kind != CollectionKind::Label
}

fn run<V, T>(
    work: impl Future<Output = T> + Send + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
    done: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) where
    V: 'static,
    T: Send + 'static,
{
    let job = cx.global::<Services>().runtime().spawn(work);
    cx.spawn_in(window, async move |this, cx| {
        let Ok(result) = job.await else {
            return;
        };
        let _ = this.update_in(cx, |this, window, cx| done(this, result, window, cx));
    })
    .detach();
}

pub struct EditDialog {
    account_id: String,
    entry: CollectionEntry,
    name: Entity<InputState>,
    color: Option<String>,
    tried: bool,
    edited: bool,
    open: bool,
    busy: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for EditDialog {}

impl EditDialog {
    pub fn new(
        account_id: String,
        entry: CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        name.update(cx, |input, cx| {
            input.set_value(entry.node.name.clone(), window, cx);
            input.select_all(window, cx);
        });
        let subs =
            vec![
                cx.subscribe_in(
                    &name,
                    window,
                    |this, _, event: &InputEvent, window, cx| match event {
                        InputEvent::PressEnter { .. } => this.save(window, cx),
                        InputEvent::Change => {
                            this.edited = true;
                            cx.notify();
                        }
                        _ => {}
                    },
                ),
            ];
        Self {
            color: shown_color(&entry.node.kind, entry.node.color.as_deref()),
            account_id,
            entry,
            name,
            tried: false,
            edited: false,
            open: true,
            busy: false,
            error: None,
            _subs: subs,
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    fn problem(&self, cx: &App) -> Option<NameProblem> {
        let typed = self.typed(cx);
        if typed == self.entry.node.name {
            return None;
        }
        let node = &self.entry.node;
        name_problem(
            &nodes(&core(cx), &self.account_id, &node.kind),
            &node.kind,
            node.parent_id.as_deref(),
            &typed,
            Some(&node.id),
        )
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tried = true;
        if self.problem(cx).is_some() || self.busy || !self.open {
            cx.notify();
            return;
        }
        let name = self.typed(cx);
        let unchanged = name == self.entry.node.name
            && self.color == shown_color(&self.entry.node.kind, self.entry.node.color.as_deref());
        if unchanged {
            self.close(cx);
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = core(cx);
        let account = self.account_id.clone();
        let id = self.entry.node.id.clone();
        let change = Edit {
            name: Some(name),
            color: Some(self.color.clone()),
            favorite: None,
        };
        run(
            async move { ops::edit(&core, &account, &id, change).await },
            window,
            cx,
            |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.close(cx),
                    Err(err) => {
                        this.error = Some(error_text(
                            &err,
                            &this.entry.node.kind,
                            m::mail_collection_update_failed(),
                        ));
                        cx.notify();
                    }
                }
            },
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.open {
            return;
        }
        self.open = false;
        cx.emit(DialogEvent::Closed);
        cx.notify();
    }
}

impl Render for EditDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let kind = self.entry.node.kind.clone();
        let folder = is_folder(&kind);
        let problem = self.problem(cx);
        let message = problem
            .filter(|_| self.edited || self.tried)
            .map(|p| name_text(&kind, p));
        let label = if folder {
            m::mail_collection_folder_name()
        } else {
            m::mail_collection_label_name()
        };
        let focus = self.name.read(cx).focus_handle(cx);
        let save = cx.entity().downgrade();
        let close = save.clone();
        let pick = save.clone();
        ConfirmDialog::new(
            "collection-edit",
            if folder {
                m::mail_collection_edit_folder()
            } else {
                m::mail_collection_edit_label()
            },
            m::mail_collection_save(),
        )
        .open(self.open)
        .icon(IconName::Pencil)
        .subtitle(self.entry.path.clone())
        .busy(self.busy)
        .disabled(self.tried && problem.is_some())
        .error(self.error.clone())
        .focus_body(&focus)
        .theme(theme)
        .on_confirm(move |window, cx| {
            let _ = save.update(cx, |this, cx| this.save(window, cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
        .child(
            DialogField::new(
                label,
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        TextField::new("collection-edit-name", &self.name)
                            .label(label)
                            .invalid(message.is_some())
                            .disabled(self.busy)
                            .theme(theme),
                    )
                    .child(
                        Status::new("collection-edit-status")
                            .tone(Tone::Bad)
                            .text(message.unwrap_or_default())
                            .theme(theme),
                    ),
            )
            .theme(theme),
        )
        .child(
            DialogField::new(
                m::mail_collection_color(),
                ColorSwatches::new("collection-edit-color", swatches(&kind))
                    .value(self.color.clone())
                    .label(m::mail_collection_color())
                    .disabled(self.busy)
                    .theme(theme)
                    .on_change(move |value, _, cx| {
                        let _ = pick.update(cx, |this, cx| {
                            this.color = value.map(|v| v.to_string());
                            cx.notify();
                        });
                    }),
            )
            .theme(theme),
        )
    }
}

pub struct MoveDialog {
    account_id: String,
    entry: CollectionEntry,
    query: Entity<InputState>,
    choice: Option<String>,
    open: bool,
    busy: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for MoveDialog {}

impl MoveDialog {
    pub fn new(
        account_id: String,
        entry: CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = if is_folder(&entry.node.kind) {
            m::mail_collection_move_find_folder()
        } else {
            m::mail_collection_move_find_label()
        };
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(find));
        let subs = vec![cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        Self {
            account_id,
            entry,
            query,
            choice: None,
            open: true,
            busy: false,
            error: None,
            _subs: subs,
        }
    }

    fn reason(&self, nodes: &[CollectionNode], target: Option<&str>) -> Option<String> {
        let node = &self.entry.node;
        if node.parent_id.as_deref() == target {
            return Some(m::mail_collection_move_already_here().to_owned());
        }
        move_problem(nodes, &node.id, target).map(|p| move_text(&node.kind, p))
    }

    fn target(&self) -> Option<Option<String>> {
        self.choice.as_ref().map(|c| (c != TOP).then(|| c.clone()))
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target() else {
            return;
        };
        let core = core(cx);
        let nodes = nodes(&core, &self.account_id, &self.entry.node.kind);
        if self.busy || !self.open || self.reason(&nodes, target.as_deref()).is_some() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let account = self.account_id.clone();
        let id = self.entry.node.id.clone();
        run(
            async move { ops::move_to(&core, &account, &id, target, None).await },
            window,
            cx,
            |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.close(cx),
                    Err(err) => {
                        this.error = Some(error_text(
                            &err,
                            &this.entry.node.kind,
                            m::mail_collection_update_failed(),
                        ));
                        cx.notify();
                    }
                }
            },
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.open {
            return;
        }
        self.open = false;
        cx.emit(DialogEvent::Closed);
        cx.notify();
    }
}

impl Render for MoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let kind = self.entry.node.kind.clone();
        let folder = is_folder(&kind);
        let core = core(cx);
        let all_entries = entries(&core, &self.account_id, &kind);
        let nodes: Vec<CollectionNode> = all_entries.iter().map(|e| e.node.clone()).collect();
        let all = without_sealed(all_entries);
        let query = self.query.read(cx).value().to_string();
        let filtering = !query.trim().is_empty();
        let shown: Vec<CollectionEntry> = if filtering {
            filter_entries(&all, &query).into_iter().cloned().collect()
        } else {
            all.clone()
        };
        let ambiguous = ambiguous_names(all.iter().map(|e| e.node.name.as_str()));
        let mut items = Vec::new();
        if !filtering {
            let mut top = RadioItem::new(TOP, m::mail_collection_no_parent());
            if let Some(why) = self.reason(&nodes, None) {
                top = top.hint(why).disabled(true);
            }
            items.push(top.disabled(self.busy || self.reason(&nodes, None).is_some()));
        }
        for e in &shown {
            let why = self.reason(&nodes, Some(&e.node.id));
            let path =
                (filtering || ambiguous.contains(&fold_name(&e.node.name))).then(|| e.path.clone());
            let mut item = RadioItem::new(e.node.id.clone(), e.node.name.clone())
                .indent(if filtering {
                    0.0
                } else {
                    (e.depth + 1) as f32 * MOVE_INDENT
                })
                .disabled(self.busy || why.is_some());
            if let Some(hint) = why.or(path) {
                item = item.hint(hint);
            }
            items.push(item);
        }
        let valid = self
            .target()
            .is_some_and(|t| self.reason(&nodes, t.as_deref()).is_none());
        let find = (all.len() > FIND_AFTER || filtering).then(|| {
            SearchField::new("collection-move-find", &self.query)
                .size(FieldSize::Sm)
                .label(if folder {
                    m::mail_collection_move_find_folder()
                } else {
                    m::mail_collection_move_find_label()
                })
                .theme(theme)
        });
        let empty = (filtering && shown.is_empty()).then(|| {
            prose(theme)
                .id("collection-move-empty")
                .role(Role::Status)
                .child(Text::new(
                    "text".into(),
                    m::mail_sidebar_find_empty().into(),
                ))
                .a11y_state(false, false)
                .live(accesskit::Live::Polite)
        });
        let confirm = cx.entity().downgrade();
        let close = confirm.clone();
        let pick = confirm.clone();
        ConfirmDialog::new(
            "collection-move",
            if folder {
                m::mail_collection_move_folder_title()
            } else {
                m::mail_collection_move_label_title()
            },
            m::mail_collection_move_confirm(),
        )
        .open(self.open)
        .icon(IconName::FolderArrowDown)
        .subtitle(self.entry.path.clone())
        .busy(self.busy)
        .disabled(!valid)
        .error(self.error.clone())
        .theme(theme)
        .on_confirm(move |window, cx| {
            let _ = confirm.update(cx, |this, cx| this.confirm(window, cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
        .child(
            prose(theme).child(Text::new(
                "collection-move-desc".into(),
                if folder {
                    m::mail_collection_move_desc_folder()
                } else {
                    m::mail_collection_move_desc_label()
                }
                .into(),
            )),
        )
        .when_some(find, |d, find| d.child(div().mt(px(10.0)).child(find)))
        .child(
            div().mt(px(10.0)).child(
                ScrollArea::vertical("collection-move-list")
                    .max_h(px(LIST_MAX))
                    .theme(theme)
                    .child(
                        RadioGroup::new("collection-move-targets", items)
                            .value(self.choice.clone())
                            .label(m::mail_collection_move_where())
                            .theme(theme)
                            .on_change(move |value, _, cx| {
                                let _ = pick.update(cx, |this, cx| {
                                    this.choice = Some(value.to_string());
                                    cx.notify();
                                });
                            }),
                    )
                    .children(empty),
            ),
        )
    }
}

pub struct DeleteDialog {
    account_id: String,
    entry: CollectionEntry,
    destination: SharedString,
    folder: Entity<Select>,
    has_others: bool,
    open: bool,
    busy: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DialogEvent> for DeleteDialog {}

const ARCHIVE: &str = "archive";
const INBOX: &str = "inbox";
const OTHER: &str = "folder";

impl DeleteDialog {
    pub fn new(
        account_id: String,
        entry: CollectionEntry,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let others: Vec<SelectOption> =
            without_sealed(entries(&core(cx), &account_id, &CollectionKind::Folder))
                .into_iter()
                .filter(|f| f.node.id != entry.node.id)
                .map(|f| SelectOption::new(f.node.id, f.path))
                .collect();
        let has_others = !others.is_empty();
        let folder = cx.new(|cx| {
            Select::new("collection-delete-folder", others, cx)
                .size(FieldSize::Sm)
                .label(m::mail_collection_delete_other_folder())
                .placeholder(m::mail_collection_delete_pick_folder())
        });
        let subs = vec![cx.subscribe(&folder, |_, _, _: &SelectChanged, cx| cx.notify())];
        Self {
            account_id,
            entry,
            destination: ARCHIVE.into(),
            folder,
            has_others,
            open: true,
            busy: false,
            error: None,
            _subs: subs,
        }
    }

    fn children(&self, cx: &App) -> Vec<String> {
        child_ids(
            &nodes(&core(cx), &self.account_id, &self.entry.node.kind),
            &self.entry.node.id,
        )
    }

    fn chosen(&self, cx: &App) -> Option<(String, String)> {
        let id = self.folder.read(cx).selected_value()?.to_string();
        let core = core(cx);
        entries(&core, &self.account_id, &CollectionKind::Folder)
            .into_iter()
            .find(|f| f.node.id == id && !f.node.sealed)
            .map(|f| (f.node.id, f.path))
    }

    fn destination(&self, cx: &App) -> Option<Destination> {
        match self.destination.as_ref() {
            INBOX => Some(Destination::Inbox),
            OTHER => self.chosen(cx).map(|(id, _)| Destination::Folder(id)),
            _ => Some(Destination::Archive),
        }
    }

    fn lift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let kids = self.children(cx);
        if kids.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = core(cx);
        let account = self.account_id.clone();
        let parent = self.entry.node.parent_id.clone();
        run(
            async move {
                for kid in kids {
                    ops::move_to(&core, &account, &kid, parent.clone(), None).await?;
                }
                Ok::<(), CollectionError>(())
            },
            window,
            cx,
            |this, result, _, cx| {
                this.busy = false;
                if let Err(err) = result {
                    this.error = Some(error_text(
                        &err,
                        &this.entry.node.kind,
                        m::mail_collection_update_failed(),
                    ));
                }
                cx.notify();
            },
        );
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.open || !self.children(cx).is_empty() {
            return;
        }
        let kind = self.entry.node.kind.clone();
        let destination = if is_folder(&kind) {
            let Some(dest) = self.destination(cx) else {
                return;
            };
            Some(dest)
        } else {
            None
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = core(cx);
        let account = self.account_id.clone();
        let id = self.entry.node.id.clone();
        let sent = destination.clone();
        run(
            async move { ops::remove(&core, &account, &id, sent).await },
            window,
            cx,
            move |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        this.open = false;
                        cx.emit(DialogEvent::Deleted {
                            id: this.entry.node.id.clone(),
                            kind: this.entry.node.kind.clone(),
                            name: this.entry.node.name.clone(),
                            destination,
                        });
                        cx.emit(DialogEvent::Closed);
                        cx.notify();
                    }
                    Err(err) => {
                        this.error = Some(error_text(
                            &err,
                            &kind,
                            if is_folder(&kind) {
                                m::mail_collection_delete_folder_failed()
                            } else {
                                m::mail_collection_delete_label_failed()
                            },
                        ));
                        cx.notify();
                    }
                }
            },
        );
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.open {
            return;
        }
        self.open = false;
        cx.emit(DialogEvent::Closed);
        cx.notify();
    }
}

impl Render for DeleteDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let kind = self.entry.node.kind.clone();
        let folder = is_folder(&kind);
        let kids = self.children(cx);
        let core = core(cx);
        let parent_path = self.entry.node.parent_id.as_deref().and_then(|p| {
            entries(&core, &self.account_id, &kind)
                .into_iter()
                .find(|e| e.node.id == p)
                .map(|e| e.path)
        });
        let has_others = self.has_others;
        let chosen = self.chosen(cx);
        let ready = kids.is_empty() && (!folder || self.destination(cx).is_some());
        let place: String = match self.destination.as_ref() {
            INBOX => m::mail_folder_inbox().to_owned(),
            OTHER => chosen
                .map(|(_, path)| path)
                .unwrap_or_else(|| m::mail_collection_delete_chosen_folder().to_owned()),
            _ => m::mail_folder_archive().to_owned(),
        };
        let body = if !kids.is_empty() {
            let lift = cx.entity().downgrade();
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(12.0))
                .child(
                    prose(theme).child(Text::new(
                        "collection-delete-blocked".into(),
                        if folder {
                            m::mail_collection_delete_blocked_folder(kids.len() as u64)
                        } else {
                            m::mail_collection_delete_blocked_label(kids.len() as u64)
                        }
                        .into(),
                    )),
                )
                .child(
                    Button::new("collection-delete-lift")
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .label(match parent_path {
                            Some(path) => m::mail_collection_delete_lift_into(path),
                            None => m::mail_collection_delete_lift_top().to_owned(),
                        })
                        .disabled(self.busy)
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let _ = lift.update(cx, |this, cx| this.lift(window, cx));
                        }),
                )
                .child(
                    prose(theme).child(Text::new(
                        "collection-delete-hint".into(),
                        if folder {
                            m::mail_collection_delete_blocked_hint_folder()
                        } else {
                            m::mail_collection_delete_blocked_hint_label()
                        }
                        .into(),
                    )),
                )
                .into_any_element()
        } else if folder {
            let pick = cx.entity().downgrade();
            let mut options = vec![
                RadioItem::new(ARCHIVE, m::mail_folder_archive()),
                RadioItem::new(INBOX, m::mail_folder_inbox()),
            ];
            if has_others {
                options.push(RadioItem::new(
                    OTHER,
                    m::mail_collection_delete_other_folder(),
                ));
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    DialogField::new(
                        m::mail_collection_delete_where(),
                        RadioGroup::new("collection-delete-where", options)
                            .value(Some(self.destination.clone()))
                            .label(m::mail_collection_delete_where())
                            .disabled(self.busy)
                            .theme(theme)
                            .on_change(move |value, _, cx| {
                                let _ = pick.update(cx, |this, cx| {
                                    this.destination = value;
                                    cx.notify();
                                });
                            }),
                    )
                    .theme(theme),
                )
                .when(self.destination.as_ref() == OTHER, |el| {
                    el.child(self.folder.clone())
                })
                .child(
                    prose(theme)
                        .child(Text::new(
                            "collection-delete-body".into(),
                            m::mail_collection_delete_folder_body(&place).into(),
                        ))
                        .child(Text::new(
                            "collection-delete-hint".into(),
                            m::mail_collection_delete_folder_hint(&place).into(),
                        )),
                )
                .into_any_element()
        } else {
            prose(theme)
                .child(Text::new(
                    "collection-delete-body".into(),
                    m::mail_collection_delete_label_body().into(),
                ))
                .into_any_element()
        };
        let confirm = cx.entity().downgrade();
        let close = confirm.clone();
        ConfirmDialog::new(
            "collection-delete",
            if folder {
                m::mail_collection_delete_folder_title()
            } else {
                m::mail_collection_delete_label_title()
            },
            if folder {
                m::mail_collection_delete_folder()
            } else {
                m::mail_collection_delete_label()
            },
        )
        .open(self.open)
        .danger()
        .icon(IconName::TrashCan)
        .subtitle(self.entry.path.clone())
        .busy(self.busy)
        .disabled(!ready)
        .error(self.error.clone())
        .theme(theme)
        .on_confirm(move |window, cx| {
            let _ = confirm.update(cx, |this, cx| this.confirm(window, cx));
        })
        .on_close(move |_, cx| {
            let _ = close.update(cx, |this, cx| this.close(cx));
        })
        .child(body)
    }
}
