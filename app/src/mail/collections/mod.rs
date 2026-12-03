use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, DispatchPhase, DragMoveEvent, ElementId, Entity,
    FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Transformation,
    WeakEntity, Window, accesskit, canvas, div, px, radians, relative,
};
use thelemail_core::account::settings::{MailSidebar, SidebarSection};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::api::messages::CollectionUnread;
use thelemail_core::collections::tree::{
    CollectionEntry, ancestor_ids, filter_entries, sibling_ids, typeahead_target, visible_entries,
    without_sealed,
};
use thelemail_core::{CoreEvent, account, collections};
use thelemail_i18n::m;
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::{FieldSize, SearchField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::layout::nav_is_drawer;
use thelemail_ui::load_state::indicator;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::motion::{EASE, FAST, Spec, animate};
use thelemail_ui::overlay::{Align, ContextMenu, DropdownMenu, Placement, Popover};
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::skeleton::Skeleton;
use thelemail_ui::state::{INDICATOR_MIN, Resource};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_XS};
use thelemail_ui::tree_row::{Leading, TreeRow};

mod actions;
mod create;
pub mod dialogs;
mod drag;
mod menu;
mod text;

use self::create::CreateForm;
use self::dialogs::{DeleteDialog, EditDialog, MoveDialog};
use self::drag::{CollectionDrag, Dragging};
use super::MailShell;
use crate::bridge::{Hub, HubEvent};
use crate::nav::navigator;
use crate::router::{AccountPage, MailFolder, MailQuery, Route};
use crate::services::Services;

const FILTER_THRESHOLD: usize = 12;
const TYPEAHEAD: Duration = Duration::from_millis(600);
const MENU_WIDTH: f32 = 240.0;
const FLIP: Spec = Spec::new(FAST, EASE);
const CREATE_WIDTH: f32 = 280.0;
const DIALOG_LINGER: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Sec {
    Favorites,
    Folders,
    Labels,
}

impl Sec {
    fn setting(self) -> SidebarSection {
        match self {
            Self::Favorites => SidebarSection::Favorites,
            Self::Folders => SidebarSection::Folders,
            Self::Labels => SidebarSection::Labels,
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Favorites => "favorites",
            Self::Folders => "folders",
            Self::Labels => "labels",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Favorites => m::mail_sidebar_favorites(),
            Self::Folders => m::mail_collection_folders(),
            Self::Labels => m::mail_collection_labels(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    Pending,
    Failed,
    Ready,
}

struct Model {
    raw_folders: Vec<CollectionEntry>,
    raw_labels: Vec<CollectionEntry>,
    folders: Vec<CollectionEntry>,
    labels: Vec<CollectionEntry>,
    favorites: Vec<CollectionEntry>,
    live: HashSet<String>,
    parents: HashSet<String>,
    counts: HashMap<String, CollectionUnread>,
    load: Load,
    prefs: MailSidebar,
    expanded: HashSet<String>,
    active: Option<(CollectionKind, String)>,
    query: String,
}

impl Model {
    fn filtering(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn collapsed(&self, sec: Sec) -> bool {
        self.prefs.collapsed.contains(&sec.setting())
    }

    fn all(&self) -> impl Iterator<Item = &CollectionEntry> {
        self.folders.iter().chain(self.labels.iter())
    }

    fn full(&self, kind: &CollectionKind) -> &[CollectionEntry] {
        match kind {
            CollectionKind::Label => &self.raw_labels,
            _ => &self.raw_folders,
        }
    }
}

enum Dialog {
    Edit(Entity<EditDialog>),
    Move(Entity<MoveDialog>),
    Delete(Entity<DeleteDialog>),
}

impl Dialog {
    fn element(&self) -> AnyElement {
        match self {
            Self::Edit(view) => view.clone().into_any_element(),
            Self::Move(view) => view.clone().into_any_element(),
            Self::Delete(view) => view.clone().into_any_element(),
        }
    }

    fn id(&self) -> gpui_kit::EntityId {
        match self {
            Self::Edit(view) => view.entity_id(),
            Self::Move(view) => view.entity_id(),
            Self::Delete(view) => view.entity_id(),
        }
    }
}

struct Creating {
    sec: Sec,
    row: String,
    form: Entity<CreateForm>,
    _sub: Subscription,
}

#[derive(Clone)]
struct Row {
    entry: CollectionEntry,
    flat: bool,
    filtering: bool,
    kids: bool,
    open: bool,
}

impl Row {
    fn expandable(&self) -> bool {
        self.kids && !self.filtering
    }
}

#[derive(Clone, Copy)]
struct Tree<'a> {
    sec: Sec,
    rows: &'a [Row],
    tab: Option<usize>,
    model: &'a Model,
    touch: bool,
    theme: Theme,
}

pub struct CollectionsPane {
    account_id: String,
    slot: u8,
    shell: WeakEntity<MailShell>,
    query: Entity<InputState>,
    handles: HashMap<(Sec, String), FocusHandle>,
    local: Option<MailSidebar>,
    revealed: HashSet<String>,
    revealed_for: Option<String>,
    typed: String,
    typed_at: Option<Instant>,
    menu_for: Option<(Sec, String)>,
    drag: Option<Dragging>,
    dialog: Option<Dialog>,
    dialog_subs: Vec<Subscription>,
    creating: Option<Creating>,
    settled: Option<(String, u64)>,
    spoken: Option<(String, u64)>,
    seq: u64,
    _events: Vec<Subscription>,
}

pub fn new(
    account_id: String,
    slot: u8,
    shell: WeakEntity<MailShell>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<CollectionsPane> {
    cx.new(|cx| CollectionsPane::new(account_id, slot, shell, window, cx))
}

impl CollectionsPane {
    fn new(
        account_id: String,
        slot: u8,
        shell: WeakEntity<MailShell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(m::mail_sidebar_find()));
        let typing = cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let hub = cx.global::<Hub>().0.clone();
        let core = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            let HubEvent::Core(event) = event else {
                return;
            };
            let id = match event {
                CoreEvent::CollectionsChanged { account_id }
                | CoreEvent::CountsChanged { account_id }
                | CoreEvent::SettingsChanged { account_id } => account_id,
                _ => return,
            };
            if *id == this.account_id {
                cx.notify();
            }
        });
        Self {
            account_id,
            slot,
            shell,
            query,
            handles: HashMap::new(),
            local: None,
            revealed: HashSet::new(),
            revealed_for: None,
            typed: String::new(),
            typed_at: None,
            menu_for: None,
            drag: None,
            dialog: None,
            dialog_subs: Vec::new(),
            creating: None,
            settled: None,
            spoken: None,
            seq: 0,
            _events: vec![typing, core],
        }
    }

    fn model(&mut self, cx: &App) -> Model {
        let core = cx.global::<Services>().core();
        let store = core.collections();
        let raw_folders = store
            .entries(&self.account_id, CollectionKind::Folder)
            .unwrap_or_default();
        let raw_labels = store
            .entries(&self.account_id, CollectionKind::Label)
            .unwrap_or_default();
        let live: HashSet<String> = raw_folders
            .iter()
            .chain(raw_labels.iter())
            .map(|e| e.node.id.clone())
            .collect();
        let folders = without_sealed(raw_folders.clone());
        let labels = without_sealed(raw_labels.clone());
        let favorites = store.favorites(&self.account_id).unwrap_or_default();
        let parents: HashSet<String> = folders
            .iter()
            .chain(labels.iter())
            .filter_map(|e| e.node.parent_id.clone())
            .collect();
        let load = match store.get(&self.account_id) {
            Resource::Failed { data: None, .. } => Load::Failed,
            Resource::Loaded(_) | Resource::Refreshing(_) | Resource::Failed { .. }
                if !store.names_pending(&self.account_id) =>
            {
                Load::Ready
            }
            _ => Load::Pending,
        };
        let mut counts = HashMap::new();
        if let Some(c) = core.counts().data(&self.account_id) {
            counts.extend(c.labels);
            counts.extend(c.folders);
        }
        let prefs = self.prefs(cx);
        let route = navigator(cx).read(cx).current().clone();
        let active = match route {
            Route::Account {
                page:
                    AccountPage::Mail {
                        folder: MailFolder::Folder(id),
                        ..
                    },
                ..
            } => Some((CollectionKind::Folder, id)),
            Route::Account {
                page:
                    AccountPage::Mail {
                        folder: MailFolder::Label(id),
                        ..
                    },
                ..
            } => Some((CollectionKind::Label, id)),
            _ => None,
        };
        let active_id = active.as_ref().map(|(_, id)| id.clone());
        if active_id != self.revealed_for {
            let all: Vec<CollectionEntry> = folders.iter().chain(labels.iter()).cloned().collect();
            self.revealed = active_id
                .as_deref()
                .map(|id| ancestor_ids(&all, id).into_iter().collect())
                .unwrap_or_default();
            self.revealed_for = active_id;
        }
        let expanded = prefs
            .expanded
            .iter()
            .cloned()
            .chain(self.revealed.iter().cloned())
            .collect();
        Model {
            raw_folders,
            raw_labels,
            folders,
            labels,
            favorites,
            live,
            parents,
            counts,
            load,
            prefs,
            expanded,
            active,
            query: self.query.read(cx).value().to_string(),
        }
    }

    fn prefs(&self, cx: &App) -> MailSidebar {
        cx.global::<Services>()
            .core()
            .account()
            .settings(&self.account_id)
            .data()
            .map(|s| s.mail_sidebar.clone())
            .or_else(|| self.local.clone())
            .unwrap_or_default()
    }

    fn persist(
        &mut self,
        mut next: MailSidebar,
        live: &HashSet<String>,
        loaded: bool,
        cx: &mut App,
    ) {
        if loaded {
            next.expanded.retain(|id| live.contains(id));
        }
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let settled = core.account().settings(&self.account_id).data().is_some();
        if settled {
            self.local = None;
            let id = self.account_id.clone();
            services
                .runtime()
                .spawn(async move { account::persist_mail_sidebar(&core, &id, next) });
        } else {
            self.local = Some(next);
        }
    }

    fn set_expanded(&mut self, ids: &[String], open: bool, cx: &mut Context<Self>) {
        let model = self.model(cx);
        let mut next = model.expanded.clone();
        for id in ids {
            if open {
                next.insert(id.clone());
            } else {
                next.remove(id);
            }
        }
        if !open {
            self.revealed.retain(|id| !ids.contains(id));
        }
        let mut prefs = model.prefs.clone();
        let mut list: Vec<String> = next.into_iter().collect();
        list.sort();
        prefs.expanded = list;
        self.persist(prefs, &model.live, model.load == Load::Ready, cx);
        cx.notify();
    }

    fn toggle_section(&mut self, sec: Sec, cx: &mut Context<Self>) {
        let model = self.model(cx);
        let mut prefs = model.prefs.clone();
        let section = sec.setting();
        if let Some(at) = prefs.collapsed.iter().position(|s| *s == section) {
            prefs.collapsed.remove(at);
        } else {
            prefs.collapsed.push(section);
        }
        self.persist(prefs, &model.live, model.load == Load::Ready, cx);
        cx.notify();
    }

    fn subtree_parents(&self, id: &str, model: &Model, cx: &App) -> Vec<String> {
        cx.global::<Services>()
            .core()
            .collections()
            .subtree(&self.account_id, id)
            .into_iter()
            .filter(|x| model.parents.contains(x))
            .collect()
    }

    fn handle(&mut self, sec: Sec, id: &str, cx: &mut App) -> FocusHandle {
        self.handles
            .entry((sec, id.to_owned()))
            .or_insert_with(|| cx.focus_handle())
            .clone()
    }

    fn rows(&self, sec: Sec, model: &Model) -> Vec<Row> {
        let filtering = model.filtering();
        let (entries, flat): (Vec<CollectionEntry>, bool) = match sec {
            Sec::Favorites => (model.favorites.clone(), true),
            Sec::Folders => (model.folders.clone(), false),
            Sec::Labels => (model.labels.clone(), false),
        };
        let entries: Vec<CollectionEntry> = if filtering && !flat {
            filter_entries(&entries, &model.query)
                .into_iter()
                .cloned()
                .collect()
        } else {
            entries
        };
        let shown: Vec<CollectionEntry> = if flat || filtering {
            entries
        } else {
            visible_entries(&entries, &model.expanded)
                .into_iter()
                .cloned()
                .collect()
        };
        shown
            .into_iter()
            .map(|entry| {
                let kids = !flat && model.parents.contains(&entry.node.id);
                let open = kids && (filtering || model.expanded.contains(&entry.node.id));
                Row {
                    flat,
                    filtering,
                    kids,
                    open,
                    entry,
                }
            })
            .collect()
    }

    fn is_active(entry: &CollectionEntry, model: &Model) -> bool {
        model
            .active
            .as_ref()
            .is_some_and(|(kind, id)| *kind == entry.node.kind && *id == entry.node.id)
    }

    fn tab_index(&self, sec: Sec, rows: &[Row], model: &Model, window: &Window) -> Option<usize> {
        rows.iter()
            .position(|r| {
                self.handles
                    .get(&(sec, r.entry.node.id.clone()))
                    .is_some_and(|h| h.is_focused(window))
            })
            .or_else(|| rows.iter().position(|r| Self::is_active(&r.entry, model)))
            .or_else(|| (!rows.is_empty()).then_some(0))
    }

    fn focus_row(&mut self, sec: Sec, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.handle(sec, id, cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn settle(&mut self, id: &str) {
        self.seq += 1;
        self.settled = Some((id.to_owned(), self.seq));
    }

    fn announce(&mut self, text: String, cx: &mut Context<Self>) {
        self.seq += 1;
        self.spoken = Some((text, self.seq));
        cx.notify();
    }

    fn dialog_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.dialog.as_ref().map(Dialog::id) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DIALOG_LINGER).await;
            let _ = this.update(cx, |this, cx| {
                if this.dialog.as_ref().map(Dialog::id) == Some(id) {
                    this.dialog = None;
                    this.dialog_subs.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open(&mut self, entry: &CollectionEntry, direct: bool, cx: &mut Context<Self>) {
        let folder = match entry.node.kind {
            CollectionKind::Label => MailFolder::Label(entry.node.id.clone()),
            _ => MailFolder::Folder(entry.node.id.clone()),
        };
        if direct {
            let mut query = MailQuery::default();
            query.direct = true;
            let route = Route::Account {
                slot: self.slot,
                page: AccountPage::Mail {
                    folder,
                    id: None,
                    query,
                },
            };
            self.shell
                .update(cx, |shell, cx| shell.open_route(route, cx))
                .ok();
        } else {
            self.shell
                .update(cx, |shell, cx| shell.open_folder(folder, cx))
                .ok();
        }
    }

    fn tree_key(
        &mut self,
        sec: Sec,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model = self.model(cx);
        let rows = self.rows(sec, &model);
        let Some(i) = rows.iter().position(|r| {
            self.handles
                .get(&(sec, r.entry.node.id.clone()))
                .is_some_and(|h| h.is_focused(window))
        }) else {
            return;
        };
        let stroke = &event.keystroke;
        let mods = &stroke.modifiers;
        let lift = match stroke.key.as_str() {
            "up" => Some(-1),
            "down" => Some(1),
            _ => None,
        };
        if mods.alt
            && mods.shift
            && !mods.control
            && !mods.platform
            && let Some(delta) = lift
        {
            cx.stop_propagation();
            window.prevent_default();
            let entry = rows[i].entry.clone();
            self.shift(sec, &entry, delta, window, cx);
            return;
        }
        if mods.alt || mods.control || mods.platform {
            return;
        }
        let row = rows[i].clone();
        let id = row.entry.node.id.clone();
        let target = match stroke.key.as_str() {
            "down" => rows.get(i + 1).map(|r| r.entry.node.id.clone()),
            "up" => i.checked_sub(1).map(|j| rows[j].entry.node.id.clone()),
            "home" => rows.first().map(|r| r.entry.node.id.clone()),
            "end" => rows.last().map(|r| r.entry.node.id.clone()),
            "right" => {
                if row.flat || !row.kids {
                    return;
                }
                if !row.open {
                    self.set_expanded(&[id], true, cx);
                    cx.stop_propagation();
                    return;
                }
                rows.get(i + 1)
                    .filter(|next| next.entry.node.parent_id.as_deref() == Some(id.as_str()))
                    .map(|next| next.entry.node.id.clone())
            }
            "left" => {
                if row.flat {
                    return;
                }
                if row.open && !row.filtering {
                    self.set_expanded(&[id], false, cx);
                    cx.stop_propagation();
                    return;
                }
                row.entry
                    .node
                    .parent_id
                    .clone()
                    .filter(|p| rows.iter().any(|r| r.entry.node.id == *p))
            }
            _ => {
                let typed = stroke.key_char.as_deref().unwrap_or_default();
                if typed == "*" {
                    if row.flat || row.filtering {
                        return;
                    }
                    let all: Vec<CollectionEntry> = match sec {
                        Sec::Labels => model.labels.clone(),
                        _ => model.folders.clone(),
                    };
                    let ids: Vec<String> = sibling_ids(&all, &id)
                        .into_iter()
                        .filter(|s| model.parents.contains(s))
                        .collect();
                    self.set_expanded(&ids, true, cx);
                    cx.stop_propagation();
                    return;
                }
                if typed.chars().count() != 1 || typed == " " {
                    return;
                }
                let now = Instant::now();
                if self
                    .typed_at
                    .is_none_or(|at| now.saturating_duration_since(at) > TYPEAHEAD)
                {
                    self.typed.clear();
                }
                self.typed.push_str(typed);
                self.typed_at = Some(now);
                let names: Vec<&str> = rows.iter().map(|r| r.entry.node.name.as_str()).collect();
                typeahead_target(&names, i, &self.typed).map(|j| rows[j].entry.node.id.clone())
            }
        };
        cx.stop_propagation();
        window.prevent_default();
        if let Some(target) = target {
            self.focus_row(sec, &target, window, cx);
        }
    }

    fn find_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" if !self.query.read(cx).value().is_empty() => {
                cx.stop_propagation();
                window.prevent_default();
                self.query.update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            }
            "down" => {
                let model = self.model(cx);
                if let Some((sec, id)) = self.first_stop(&model, window) {
                    cx.stop_propagation();
                    window.prevent_default();
                    self.focus_row(sec, &id, window, cx);
                }
            }
            _ => {}
        }
    }

    fn first_stop(&self, model: &Model, window: &Window) -> Option<(Sec, String)> {
        [Sec::Favorites, Sec::Folders, Sec::Labels]
            .into_iter()
            .filter(|sec| {
                self.section_shown(*sec, model) && (model.filtering() || !model.collapsed(*sec))
            })
            .find_map(|sec| {
                let rows = self.rows(sec, model);
                self.tab_index(sec, &rows, model, window)
                    .map(|ix| (sec, rows[ix].entry.node.id.clone()))
            })
    }

    fn section_shown(&self, sec: Sec, model: &Model) -> bool {
        match sec {
            Sec::Favorites => {
                !model.favorites.is_empty() && !model.filtering() && model.load == Load::Ready
            }
            _ => !model.filtering() || !self.rows(sec, model).is_empty(),
        }
    }

    fn render_row(&mut self, tree: &Tree, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Tree {
            sec,
            rows,
            tab,
            model,
            touch,
            theme,
        } = *tree;
        let row = &rows[index];
        let e = &row.entry;
        let id = e.node.id.clone();
        let focus = self.handle(sec, &id, cx);
        let active = Self::is_active(e, model);
        let leading = match e.node.kind {
            CollectionKind::Label => Leading::Dot(
                e.node
                    .color
                    .as_deref()
                    .map_or(ColorToken::FgFaint, |c| collection_color(Some(c))),
            ),
            _ => Leading::Folder {
                open: row.open,
                tint: e.node.color.as_deref().map(|c| collection_color(Some(c))),
            },
        };
        let rolled = model.parents.contains(&id) && !row.open;
        let badge = model
            .counts
            .get(&id)
            .map(|c| if rolled { c.subtree } else { c.direct });
        let badge = badge.filter(|n| *n > 0);
        let label = match badge {
            Some(n) if rolled => match e.node.kind {
                CollectionKind::Label => {
                    format!("{}, {}", e.path, m::mail_sidebar_unread_sublabels(n))
                }
                _ => format!("{}, {}", e.path, m::mail_sidebar_unread_subfolders(n)),
            },
            Some(n) => format!("{}, {}", e.path, m::mail_sidebar_unread(n)),
            None => e.path.clone(),
        };
        let depth = if row.flat || row.filtering {
            0
        } else {
            e.depth
        };
        let key = format!("ctree-{}-{id}", sec.slug());
        let entries = self.menu_entries(sec, row, model, cx);
        let held = self.menu_for.as_ref() == Some(&(sec, id.clone()));
        let this = cx.entity().downgrade();
        let menu_id = id.clone();
        let more = DropdownMenu::new(SharedString::from(format!("{key}-more")))
            .width(MENU_WIDTH)
            .placement(Placement::Bottom)
            .align(Align::Start)
            .theme(theme)
            .entries(entries.clone())
            .on_toggle(move |open, _, cx| {
                let id = menu_id.clone();
                this.update(cx, |this, cx| {
                    this.menu_for = open.then_some((sec, id));
                    cx.notify();
                })
                .ok();
            })
            .trigger({
                let path = e.path.clone();
                let key = key.clone();
                move |open, toggle, _| {
                    Button::new(SharedString::from(format!("{key}-more-btn")))
                        .ghost()
                        .size(Size::IconXs)
                        .icon(IconName::Ellipsis)
                        .tab_index(-1)
                        .expanded(open)
                        .accessibility_label(m::mail_sidebar_actions(&path))
                        .theme(theme)
                        .on_click(move |_, window, cx| toggle(window, cx))
                }
            });
        let entry = e.clone();
        let opener = cx.entity().downgrade();
        let toggler = cx.entity().downgrade();
        let toggle_id = id.clone();
        let open = row.open;
        let mut tree_row = TreeRow::new(
            SharedString::from(key.clone()),
            e.node.name.clone(),
            leading,
            &focus,
        )
        .depth(depth)
        .level(depth + 1)
        .position(index, rows.len())
        .count(badge)
        .accessibility_label(label)
        .active(active)
        .touch(touch)
        .tab_stop(tab == Some(index))
        .held(held)
        .dragging(self.is_dragged(sec, &id))
        .drop_mark(self.drop_mark(sec, &id))
        .settle(
            self.settled
                .as_ref()
                .filter(|(s, _)| *s == id)
                .map(|(_, token)| *token),
        )
        .trailing(more)
        .theme(theme)
        .on_click(move |_, _, cx| {
            opener
                .update(cx, |this, cx| this.open(&entry, false, cx))
                .ok();
        });
        if row.expandable() {
            tree_row = tree_row
                .expandable(
                    open,
                    if open {
                        m::mail_sidebar_collapse_item(&e.path)
                    } else {
                        m::mail_sidebar_expand_item(&e.path)
                    },
                )
                .on_toggle(move |_, _, cx| {
                    let id = toggle_id.clone();
                    toggler
                        .update(cx, |this, cx| this.set_expanded(&[id], !open, cx))
                        .ok();
                });
        }
        let held_by = cx.entity().downgrade();
        let held_id = id.clone();
        let element = ContextMenu::new(SharedString::from(format!("{key}-menu")), tree_row)
            .width(MENU_WIDTH)
            .theme(theme)
            .entries(entries)
            .on_toggle(move |open, _, cx| {
                let id = held_id.clone();
                held_by
                    .update(cx, |this, cx| {
                        this.menu_for = open.then_some((sec, id));
                        cx.notify();
                    })
                    .ok();
            })
            .into_any_element();
        let element = self.draggable(sec, rows, index, theme, element, cx);
        let Some(form) = self
            .creating
            .as_ref()
            .filter(|c| c.sec == sec && c.row == id)
            .map(|c| c.form.clone())
        else {
            return element;
        };
        let closer = cx.entity().downgrade();
        Popover::new(SharedString::from(format!("{key}-create")))
            .open(true, move |open, window, cx| {
                if !open {
                    closer
                        .update(cx, |this, cx| this.cancel_create(window, cx))
                        .ok();
                }
            })
            .placement(Placement::Bottom)
            .align(Align::Start)
            .width(CREATE_WIDTH)
            .label(match e.node.kind {
                CollectionKind::Label => m::mail_sidebar_new_sublabel(),
                _ => m::mail_sidebar_new_subfolder(),
            })
            .theme(theme)
            .trigger(move |_, _, _| element)
            .content(move |_| div().p(px(12.0)).child(form))
            .into_any_element()
    }

    fn render_tree(
        &mut self,
        sec: Sec,
        model: &Model,
        touch: bool,
        window: &Window,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.rows(sec, model);
        let tab = self.tab_index(sec, &rows, model, window);
        let tree = Tree {
            sec,
            rows: &rows,
            tab,
            model,
            touch,
            theme,
        };
        let children: Vec<AnyElement> = (0..rows.len())
            .map(|ix| self.render_row(&tree, ix, cx))
            .collect();
        let leave = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("ctree-{}", sec.slug())))
            .key_context("CollectionTree")
            .on_drag_move::<CollectionDrag>(move |event: &DragMoveEvent<CollectionDrag>, _, cx| {
                if event.bounds.contains(&event.event.position) {
                    return;
                }
                leave.update(cx, |this, cx| this.leave_drag(sec, cx)).ok();
            })
            .flex()
            .flex_col()
            .role(Role::Tree)
            .aria_label(sec.title())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                this.tree_key(sec, event, window, cx)
            }))
            .children(children)
            .into_any_element()
    }

    fn render_head(
        &self,
        sec: Sec,
        model: &Model,
        window: &mut Window,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = !model.collapsed(sec);
        let turn = animate(
            SharedString::from(format!("ctree-head-turn-{}", sec.slug())),
            if open { 1.0 } else { 0.0 },
            FLIP,
            window,
            cx,
        );
        div()
            .flex()
            .items_center()
            .pt(px(16.0))
            .px(px(4.0))
            .pb(px(5.0))
            .child(
                div()
                    .id(SharedString::from(format!("ctree-head-{}", sec.slug())))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .px(px(5.0))
                    .py(px(3.0))
                    .my(px(-3.0))
                    .rounded(px(RADIUS_XS))
                    .cursor_pointer()
                    .font_family(FONT_MONO.name)
                    .text_size(px(10.0 * FONT_MONO.size_adjust))
                    .font_weight(FontWeight(500.0))
                    .text_color(theme.color(ColorToken::FgFaint))
                    .hover(|s| s.text_color(theme.color(ColorToken::FgMuted)))
                    .role(Role::Button)
                    .aria_expanded(open)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_section(sec, cx)))
                    .child(
                        Icon::hidden(IconName::ChevronRight)
                            .size(12.0)
                            .color(ColorToken::FgFaint)
                            .pose(Transformation::rotate(radians(
                                turn.value * std::f32::consts::FRAC_PI_2,
                            ))),
                    )
                    .child(sec.title().to_uppercase()),
            )
            .into_any_element()
    }

    fn render_pending(
        &self,
        model: &Model,
        wait: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if model.load == Load::Failed {
            let core = cx.global::<Services>().core().clone();
            let runtime = cx.global::<Services>().runtime().clone();
            let id = self.account_id.clone();
            return Some(
                div()
                    .id("ctree-failed")
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(4.0))
                    .mt(px(6.0))
                    .mx(px(9.0))
                    .mb(px(8.0))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.0 * FONT_SANS.size_adjust))
                    .line_height(relative(1.4))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .role(Role::Alert)
                    .child(m::mail_sidebar_collections_failed())
                    .child(
                        div()
                            .id("ctree-retry")
                            .cursor_pointer()
                            .font_weight(FontWeight(600.0))
                            .text_color(theme.color(ColorToken::Pine700))
                            .role(Role::Button)
                            .on_click(move |_, _, _| {
                                let core = core.clone();
                                let id = id.clone();
                                runtime.spawn(async move { collections::load(&core, &id).await });
                            })
                            .child(m::common_retry()),
                    )
                    .into_any_element(),
            );
        }
        wait.then(|| {
            div()
                .id("ctree-skel")
                .flex()
                .flex_col()
                .gap(px(10.0))
                .mt(px(8.0))
                .mx(px(12.0))
                .mb(px(10.0))
                .aria_label(m::common_loading())
                .child(
                    Skeleton::new("ctree-skel-a")
                        .w(relative(0.62))
                        .h(9.0)
                        .theme(theme),
                )
                .child(
                    Skeleton::new("ctree-skel-b")
                        .w(relative(0.44))
                        .h(9.0)
                        .theme(theme),
                )
                .into_any_element()
        })
    }
}

impl Render for CollectionsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.sweep_drag(cx);
        let touch = nav_is_drawer(f32::from(window.viewport_size().width));
        let model = self.model(cx);
        let wait = indicator(
            ElementId::Name("ctree-wait".into()),
            model.load == Load::Pending,
            self.account_id.clone(),
            INDICATOR_MIN,
            window,
            cx,
        );
        let filtering = model.filtering();
        let show_find = model.all().count() > FILTER_THRESHOLD || filtering;
        let mut body: Vec<AnyElement> = Vec::new();
        if self.section_shown(Sec::Favorites, &model) {
            body.push(self.render_head(Sec::Favorites, &model, window, theme, cx));
            if !model.collapsed(Sec::Favorites) {
                body.push(self.render_tree(Sec::Favorites, &model, touch, window, theme, cx));
            }
        }
        for sec in [Sec::Folders, Sec::Labels] {
            if filtering && self.rows(sec, &model).is_empty() {
                continue;
            }
            body.push(self.render_head(sec, &model, window, theme, cx));
            if model.collapsed(sec) && !filtering {
                continue;
            }
            if model.load == Load::Ready {
                body.push(self.render_tree(sec, &model, touch, window, theme, cx));
            } else if let Some(pending) = self.render_pending(&model, wait, theme, cx) {
                body.push(pending);
            }
        }
        if filtering
            && self.rows(Sec::Folders, &model).is_empty()
            && self.rows(Sec::Labels, &model).is_empty()
        {
            body.push(
                div()
                    .mt(px(10.0))
                    .mx(px(9.0))
                    .font_family(FONT_SANS.name)
                    .text_size(px(12.5 * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgFaint))
                    .child(m::mail_sidebar_find_empty())
                    .into_any_element(),
            );
        }
        let find = show_find.then(|| {
            div()
                .id("ctree-find")
                .flex_none()
                .mt(px(16.0))
                .mx(px(3.0))
                .capture_key_down(cx.listener(Self::find_key))
                .child(
                    SearchField::new("ctree-find-field", &self.query)
                        .size(FieldSize::Sm)
                        .label(m::mail_sidebar_find())
                        .theme(theme),
                )
        });
        let escape = self.drag.is_some().then(|| {
            let weak = cx.entity().downgrade();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let weak = weak.clone();
                    window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.keystroke.key != "escape" {
                            return;
                        }
                        let cancelled = weak
                            .update(cx, |this, cx| this.cancel_drag(window, cx))
                            .unwrap_or(false);
                        if cancelled {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });
        let spoken = self.spoken.clone();
        let live = div()
            .id("ctree-live")
            .absolute()
            .size_0()
            .overflow_hidden()
            .role(Role::Status)
            .children(spoken.map(|(text, seq)| {
                div()
                    .id(ElementId::Name(format!("ctree-live-{seq}").into()))
                    .child(text)
            }))
            .a11y_state(false, false)
            .live(accesskit::Live::Polite);
        let dialog = self.dialog.as_ref().map(Dialog::element);
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(escape)
            .child(live)
            .children(dialog)
            .children(find)
            .child(
                ScrollArea::vertical("mail-collections")
                    .flex_1()
                    .min_h_0()
                    .theme(theme)
                    .content(|c| c.flex().flex_col().pb(px(8.0)))
                    .children(body),
            )
    }
}
