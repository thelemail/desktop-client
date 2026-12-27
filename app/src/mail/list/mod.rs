#[cfg(feature = "list-bench")]
mod bench;
mod bulk;
mod header;
mod items;
pub mod keys;
mod row;
mod search_strip;
mod selection;
mod spam;

pub(crate) use row::one_line;
use thelemail_ui::zoom::px;

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::{Scrollbar, VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, div,
    linear_color_stop, linear_gradient, point,
};
use thelemail_core::account::settings::Localization;
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::api::messages::Sort;
use thelemail_core::mailbox::buckets::{DayBounds, DayBucket, day_bounds};
use thelemail_core::mailbox::present::{self, QuickAction, caps_for};
use thelemail_core::mailbox::sticky::{StickyRow, track_open_row};
use thelemail_core::mailbox::{self, MailFolder, MailRow, SearchSpec, StreamSnapshot, Undo, Verb};
use thelemail_core::{Core, CoreEvent};
use thelemail_i18n::dates::DateStyle;
use thelemail_i18n::m;
use thelemail_ui::artwork::Artwork;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::icons::IconName;
use thelemail_ui::load_state::{LoadState, indicator};
use thelemail_ui::motion::ROW_ARRIVE;
use thelemail_ui::overlay::{ConfirmDialog, Toast, Toasts};
use thelemail_ui::scroll_area::{mode, styles};
use thelemail_ui::skeleton::ListSkeleton;
use thelemail_ui::spinner::Spinner;
use thelemail_ui::state::INDICATOR_MIN;
use thelemail_ui::strip::{Strip, StripTone};
use thelemail_ui::text::tabular;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO};

use self::items::{Foot, Input, Item, Layout, Source, arrivals, top_ids};
use self::keys::Shortcut;
use self::row::RowView;
use self::selection::Selection;
use crate::bridge::{self, Hub, HubEvent, Ticket};
use crate::mail::folders;
use crate::mail::names::Names;
use crate::mail::picker::Kind;
use crate::nav::navigator;
use crate::router::{AccountPage, MailQuery, Route, SystemFolder, ViewQuery};
use crate::services::Services;

const FRESH_FOR: Duration = Duration::from_millis(700);
const LOAD_AHEAD: f32 = 320.0;
const AT_TOP: f32 = 4.0;
const TICK: Duration = Duration::from_secs(30);
const REFRESH_SPIN: Duration = Duration::from_millis(800);

const SAVED_ENTRIES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSort {
    Relevance,
    Newest,
    Oldest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    pub text: String,
    pub sort: SearchSort,
}

pub enum ListEvent {
    Search(String),
    Read,
}

impl gpui_kit::EventEmitter<ListEvent> for MessageList {}

struct Saved {
    view_key: String,
    top: f32,
    anchors: Vec<(String, f32)>,
}

pub struct MessageList {
    account_id: String,
    width: f32,
    slot: u8,
    folder: MailFolder,
    query: MailQuery,
    view: ViewQuery,
    view_key: String,
    search: Option<Committed>,
    open: Option<String>,
    ticket: Option<Ticket>,
    snapshot: StreamSnapshot,
    sticky: Option<StickyRow>,
    sticky_row: Option<MailRow>,
    layout: Layout,
    foot: Foot,
    stale: bool,
    cache: HashMap<SharedString, Rc<RowView>>,
    names: Option<Rc<Names>>,
    scroll: VirtualListScrollHandle,
    saved: HashMap<u64, Saved>,
    entry: u64,
    restore: Option<Saved>,
    to_top: bool,
    hovered: Option<SharedString>,
    fresh: HashMap<String, Instant>,
    previous_top: Vec<String>,
    snooze_dismissed: bool,
    coverage_open: bool,
    deleting: Option<String>,
    acting: Option<(SharedString, QuickAction)>,
    selection: Selection,
    count: Option<(String, bulk::Count)>,
    job: Option<bulk::Job>,
    bulk_picker: Option<bulk::BulkPicker>,
    bulk_delete: Option<Vec<String>>,
    consent: Option<spam::Consent>,
    spin_until: Option<Instant>,
    auto_flush: Option<bool>,
    overlay: Option<DayBucket>,
    asked_more: bool,
    entered: Option<Instant>,
    style: DateStyle,
    now_ms: i64,
    day: DayBounds,
    focus: FocusHandle,
    #[cfg(feature = "list-bench")]
    bench: bench::Bench,
    _events: Subscription,
    _route: Subscription,
    _theme: Subscription,
    _tick: Task<()>,
}

pub fn new(account_id: String, slot: u8, cx: &mut App) -> Entity<MessageList> {
    cx.new(|cx| MessageList::new(account_id, slot, cx))
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

impl MessageList {
    fn new(account_id: String, slot: u8, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, cx| match event {
            HubEvent::Core(CoreEvent::CollectionsChanged { account_id })
                if *account_id == this.account_id =>
            {
                this.names = None;
                this.cache.clear();
                cx.notify();
            }
            HubEvent::Core(
                CoreEvent::MailboxChanged { account_id }
                | CoreEvent::CountsChanged { account_id }
                | CoreEvent::SettingsChanged { account_id },
            ) if *account_id == this.account_id => cx.notify(),
            HubEvent::Core(CoreEvent::TrustChanged { account_id, .. })
            | HubEvent::Core(CoreEvent::AvatarsChanged { account_id, .. })
                if *account_id == this.account_id =>
            {
                this.cache.clear();
                cx.notify();
            }
            HubEvent::Missed(_) => {
                this.stale = true;
                this.cache.clear();
                cx.notify();
            }
            _ => {}
        });
        let route = cx.observe(&navigator(cx), |_, _, cx| cx.notify());
        let theme = cx.observe_global::<Theme>(|_, cx| cx.notify());
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.retime(cx)).is_err() {
                    break;
                }
            }
        });
        let now = now_ms();
        Self {
            account_id,
            width: 0.0,
            slot,
            folder: MailFolder::INBOX,
            query: MailQuery::default(),
            view: ViewQuery::default(),
            view_key: String::new(),
            search: None,
            open: None,
            ticket: None,
            snapshot: StreamSnapshot::default(),
            sticky: None,
            sticky_row: None,
            layout: Layout::default(),
            foot: Foot::None,
            stale: true,
            cache: HashMap::new(),
            names: None,
            scroll: VirtualListScrollHandle::new(),
            saved: HashMap::new(),
            entry: 0,
            restore: None,
            to_top: false,
            hovered: None,
            fresh: HashMap::new(),
            previous_top: Vec::new(),
            snooze_dismissed: false,
            coverage_open: false,
            deleting: None,
            consent: None,
            acting: None,
            selection: Selection::default(),
            count: None,
            job: None,
            bulk_picker: None,
            bulk_delete: None,
            spin_until: None,
            auto_flush: None,
            overlay: None,
            asked_more: false,
            entered: None,
            style: Localization::default().style(),
            now_ms: now,
            day: day_bounds(now, &jiff::tz::TimeZone::system()),
            focus: cx.focus_handle(),
            #[cfg(feature = "list-bench")]
            bench: bench::Bench::new(now),
            _events: events,
            _route: route,
            _theme: theme,
            _tick: tick,
        }
    }

    fn core(cx: &App) -> Arc<Core> {
        cx.global::<Services>().core().clone()
    }

    fn retime(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        self.now_ms = now;
        self.day = day_bounds(now, &jiff::tz::TimeZone::system());
        self.cache.clear();
        self.stale = true;
        cx.notify();
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    fn sync_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (route, entry) = {
            let nav = navigator(cx).read(cx);
            (nav.current().clone(), nav.entry())
        };
        let left = std::mem::replace(&mut self.entry, entry);
        let Route::Account {
            page: AccountPage::Mail { folder, id, query },
            ..
        } = route
        else {
            return;
        };
        if self.open != id {
            self.open = id;
            self.stale = true;
            if let Some(open) = &self.open
                && let Some(ix) =
                    self.layout
                        .position_of(open, &self.snapshot.rows, self.sticky_row.as_ref())
            {
                self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            }
        }
        let folder_changed = folder != self.folder;
        if folder_changed && self.search.take().is_some() {
            cx.emit(ListEvent::Search(String::new()));
        }
        let view = self.view_for(&query, &folder);
        if view == self.view && self.ticket.is_some() {
            return;
        }
        self.leave_view(left, cx);
        self.folder = folder;
        self.query = query;
        self.view_key = view.key();
        self.view = view;
        self.enter_view(folder_changed, window, cx);
    }

    fn view_for(&self, query: &MailQuery, folder: &MailFolder) -> ViewQuery {
        let Some(search) = &self.search else {
            return query.view(folder.clone());
        };
        ViewQuery {
            search: Some(SearchSpec {
                text: search.text.clone(),
                relevance: search.sort == SearchSort::Relevance,
            }),
            sort: if search.sort == SearchSort::Oldest {
                Sort::Oldest
            } else {
                Sort::Newest
            },
            ..ViewQuery::of(MailFolder::INBOX)
        }
    }

    pub fn search(&self) -> Option<&Committed> {
        self.search.as_ref()
    }

    pub fn set_search(
        &mut self,
        search: Option<Committed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search == search {
            return;
        }
        self.search = search;
        if self.ticket.is_none() {
            return;
        }
        let view = self.view_for(&self.query, &self.folder);
        if view == self.view {
            return;
        }
        let entry = self.entry;
        self.leave_view(entry, cx);
        self.view_key = view.key();
        self.view = view;
        self.to_top = true;
        self.enter_view(false, window, cx);
        cx.notify();
    }

    fn search_sort(&mut self, sort: SearchSort, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(current) = self.search.clone()
            && current.sort != sort
        {
            self.set_search(Some(Committed { sort, ..current }), window, cx);
        }
    }

    fn search_hit(&self, id: &str, cx: &App) -> Option<Arc<thelemail_core::search::RowMatch>> {
        self.search.as_ref()?;
        Self::core(cx)
            .mailbox()
            .search_state(&self.account_id, &self.view)?
            .hits
            .get(id)
            .cloned()
    }

    fn leave_view(&mut self, entry: u64, cx: &mut Context<Self>) {
        if self.ticket.is_none() {
            return;
        }
        let top = self.top();
        let anchors = self
            .layout
            .anchors(&self.snapshot.rows, self.sticky_row.as_ref(), top);
        if self.saved.len() >= SAVED_ENTRIES
            && let Some(oldest) = self.saved.keys().min().copied()
        {
            self.saved.remove(&oldest);
        }
        self.saved.insert(
            entry,
            Saved {
                view_key: self.view_key.clone(),
                top,
                anchors,
            },
        );
        if self.auto_flush == Some(true) {
            mailbox::set_auto_flush(&Self::core(cx), &self.account_id, &self.view, false);
        }
    }

    fn enter_view(&mut self, folder_changed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.restore = self
            .saved
            .remove(&self.entry)
            .filter(|saved| saved.view_key == self.view_key);
        self.set_top(0.0);
        self.ticket = Some(bridge::ticket(cx, &self.account_id, bridge::Scope::List));
        self.snapshot = StreamSnapshot::default();
        self.sticky = None;
        self.sticky_row = None;
        self.layout = Layout::default();
        self.foot = Foot::None;
        self.cache.clear();
        self.fresh.clear();
        self.previous_top.clear();
        self.hovered = None;
        self.selection.clear();
        self.count = None;
        self.bulk_picker = None;
        self.overlay = None;
        self.asked_more = false;
        self.auto_flush = None;
        self.stale = true;
        if folder_changed {
            self.snooze_dismissed = false;
        }
        self.entered = Some(Instant::now());
        let core = Self::core(cx);
        let id = self.account_id.clone();
        let view = self.view.clone();
        self.request(window, cx, async move {
            mailbox::ensure_loaded(&core, &id, &view).await;
        });
    }

    fn request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl Future<Output = ()> + Send + 'static,
    ) {
        let Some(ticket) = self.ticket.clone() else {
            return;
        };
        bridge::request_in(window, cx, ticket, work, |_, _, _, cx| cx.notify()).detach();
    }

    fn top(&self) -> f32 {
        -thelemail_ui::zoom::unzoom(self.scroll.offset().y)
    }

    fn set_top(&self, top: f32) {
        self.scroll.set_offset(point(px(0.0), px(-top.max(0.0))));
    }

    fn refresh_snapshot(&mut self, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        #[cfg(feature = "list-bench")]
        let next = bench::snapshot(&self.bench.rows);
        #[cfg(not(feature = "list-bench"))]
        let next = core.mailbox().snapshot(&self.account_id, &self.view);
        let sticky = track_open_row(&next.rows, self.open.as_deref(), self.sticky.as_ref());
        let sticky_row = sticky
            .as_ref()
            .filter(|s| Some(s.id.as_str()) == self.open.as_deref())
            .filter(|s| !next.rows.iter().any(|r| r.id == s.id))
            .map(|s| {
                core.mailbox()
                    .find_any(&self.account_id, &s.id)
                    .unwrap_or_else(|| s.row.clone())
            });
        let foot = if !next.loaded || next.rows.is_empty() {
            Foot::None
        } else if next.more_error.is_some() {
            Foot::Retry
        } else {
            Foot::Short
        };
        let rows_changed = !Arc::ptr_eq(&next.rows, &self.snapshot.rows);
        let changed = rows_changed
            || self.stale
            || foot != self.foot
            || sticky_row.as_ref().map(|r| &r.id) != self.sticky_row.as_ref().map(|r| &r.id);
        if next.loading_more || next.more_error.is_some() || next.exhausted {
            self.asked_more = false;
        }
        if !changed {
            self.snapshot = next;
            self.sticky = sticky;
            return;
        }
        let top = self.top();
        let anchors = if top > AT_TOP && !self.layout.items.is_empty() {
            self.layout
                .anchors(&self.snapshot.rows, self.sticky_row.as_ref(), top)
        } else {
            Vec::new()
        };
        if rows_changed {
            let now = Instant::now();
            for id in arrivals(&self.previous_top, &next.rows) {
                self.fresh.insert(id, now);
            }
            self.cache.clear();
            if !next.rows.is_empty() {
                self.previous_top = top_ids(&next.rows);
            }
        }
        let prune = rows_changed && next.loaded;
        self.layout = Layout::build(Input {
            rows: &next.rows,
            sticky: sticky
                .as_ref()
                .zip(sticky_row.as_ref())
                .map(|(s, r)| (s.index, r)),
            sort: self.view.sort,
            grouped: !self.view.search.as_ref().is_some_and(|spec| spec.relevance),
            now_ms: self.now_ms,
            day: self.day,
            foot,
        });
        self.snapshot = next;
        self.sticky = sticky;
        self.sticky_row = sticky_row;
        self.foot = foot;
        self.stale = false;
        if prune {
            let ids = self
                .layout
                .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
            self.selection.prune(ids);
        }
        if self.to_top {
            self.to_top = false;
            self.set_top(0.0);
        } else if !self.layout.items.is_empty()
            && let Some(saved) = self.restore.take()
        {
            let top = self
                .layout
                .restore(
                    &self.snapshot.rows,
                    self.sticky_row.as_ref(),
                    &saved.anchors,
                )
                .unwrap_or(saved.top);
            self.set_top(top);
        } else if !anchors.is_empty()
            && let Some(top) =
                self.layout
                    .restore(&self.snapshot.rows, self.sticky_row.as_ref(), &anchors)
        {
            self.set_top(top);
        }
    }

    fn sync_localization(&mut self, cx: &App) {
        let wanted = Self::core(cx).account().date_style(&self.account_id);
        if wanted != self.style {
            self.style = wanted;
            self.cache.clear();
        }
    }

    pub fn set_hovered(&mut self, id: &SharedString, hovered: bool, cx: &mut Context<Self>) {
        let next = if hovered {
            Some(id.clone())
        } else if self.hovered.as_ref() == Some(id) {
            None
        } else {
            return;
        };
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }

    pub fn check(&mut self, id: &str, range: bool, cx: &mut Context<Self>) {
        if range {
            let ids = self
                .layout
                .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
            self.selection.range(ids, id);
        } else {
            self.selection.toggle(id);
        }
        cx.notify();
    }

    fn route_with(&self, id: Option<String>, query: MailQuery) -> Route {
        Route::Account {
            slot: self.slot,
            page: AccountPage::Mail {
                folder: self.folder.clone(),
                id,
                query,
            },
        }
    }

    pub fn open(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if self.open.as_deref() == Some(id) {
            return;
        }
        let replace = self.open.is_some();
        let route = self.route_with(Some(id.to_owned()), self.query.clone());
        navigator(cx).update(cx, |nav, cx| {
            if replace {
                nav.replace(route, cx);
            } else {
                nav.push(route, cx);
            }
        });
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        let route = self.route_with(None, self.query.clone());
        navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
    }

    fn set_query(&mut self, query: MailQuery, cx: &mut Context<Self>) {
        let route = self.route_with(None, query);
        navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
    }

    pub fn shortcut(&mut self, shortcut: Shortcut, window: &mut Window, cx: &mut Context<Self>) {
        match shortcut {
            Shortcut::Close => self.close(cx),
            Shortcut::Read => cx.emit(ListEvent::Read),
            Shortcut::Next | Shortcut::Prev | Shortcut::First => {
                let ids = self
                    .layout
                    .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
                if let Some(ix) = keys::step(ids.clone(), self.open.as_deref(), shortcut)
                    && let Some(id) = ids.clone().nth(ix).map(str::to_owned)
                {
                    self.open(&id, window, cx);
                }
            }
            Shortcut::Compose => window.dispatch_action(Box::new(super::NewMessage), cx),
            Shortcut::Move if !self.selection.is_empty() => {
                self.open_bulk_picker(Kind::Move, window, cx)
            }
            Shortcut::Label if !self.selection.is_empty() => {
                self.open_bulk_picker(Kind::Label, window, cx)
            }
            Shortcut::Move => window.dispatch_action(Box::new(super::OpenMovePicker), cx),
            Shortcut::Label => window.dispatch_action(Box::new(super::OpenLabelPicker), cx),
            Shortcut::ClearSelection => self.clear_selection(cx),
            Shortcut::SelectAll => {
                let ids = self
                    .layout
                    .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
                self.selection.all(ids);
                cx.notify();
            }
            Shortcut::Toggle => {
                let ids = self
                    .layout
                    .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
                if let Some(id) = self.selection.toggle_at(ids, self.open.as_deref()) {
                    self.reveal(&id);
                }
                cx.notify();
            }
            Shortcut::ExtendNext | Shortcut::ExtendPrev => {
                let ids = self
                    .layout
                    .row_ids(&self.snapshot.rows, self.sticky_row.as_ref());
                let forward = shortcut == Shortcut::ExtendNext;
                if let Some(id) = self.selection.extend(ids, forward, self.open.as_deref()) {
                    self.reveal(&id);
                }
                cx.notify();
            }
        }
    }

    pub fn selecting(&self) -> bool {
        !self.selection.is_empty()
    }

    pub fn matching(&self) -> bool {
        self.selection.matching().is_some()
    }

    fn reveal(&self, id: &str) {
        if let Some(ix) = self
            .layout
            .position_of(id, &self.snapshot.rows, self.sticky_row.as_ref())
        {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        }
    }

    fn neighbour(&self, id: &str) -> Option<String> {
        let ids: Vec<&str> = self
            .layout
            .row_ids(&self.snapshot.rows, self.sticky_row.as_ref())
            .collect();
        let at = ids.iter().position(|x| *x == id)?;
        ids.get(at + 1)
            .or_else(|| at.checked_sub(1).and_then(|p| ids.get(p)))
            .map(|s| (*s).to_owned())
    }

    pub fn neighbours(&self, id: &str) -> (Option<String>, Option<String>) {
        let ids: Vec<&str> = self
            .layout
            .row_ids(&self.snapshot.rows, self.sticky_row.as_ref())
            .collect();
        let Some(at) = ids.iter().position(|x| *x == id) else {
            return (None, None);
        };
        (
            at.checked_sub(1).map(|p| ids[p].to_owned()),
            ids.get(at + 1).map(|s| (*s).to_owned()),
        )
    }

    pub fn advance_past(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.open.as_deref() != Some(id) {
            return;
        }
        let next = self.neighbour(id);
        let route = self.route_with(next, self.query.clone());
        navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
    }

    fn find(&self, id: &str, cx: &App) -> Option<MailRow> {
        Self::core(cx).mailbox().find_any(&self.account_id, id)
    }

    pub fn quick(
        &mut self,
        id: &SharedString,
        action: QuickAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action != QuickAction::Read
            && crate::lifecycle::grace::blocked(&self.account_id, window, cx)
        {
            return;
        }
        let Some(row) = self.find(id, cx) else {
            return;
        };
        self.acting = Some((id.clone(), action));
        let (verb, failed, toast): (Verb, &'static str, Option<String>) = match action {
            QuickAction::Delete => {
                self.deleting = Some(row.id.clone());
                cx.notify();
                return;
            }
            QuickAction::Star if row.starred => (Verb::Unstar, m::mail_err_unstar(), None),
            QuickAction::Star => (Verb::Star, m::mail_err_star(), None),
            QuickAction::Read if row.unread => (Verb::Read, m::mail_err_mark_read(), None),
            QuickAction::Read => (Verb::Unread, m::mail_err_mark_unread(), None),
            QuickAction::Archive => (
                Verb::Archive,
                m::mail_err_archive(),
                Some(m::mail_toast_archived().into()),
            ),
            QuickAction::Trash => (
                Verb::Trash,
                m::mail_err_move_trash(),
                Some(m::mail_toast_moved_trash().into()),
            ),
            QuickAction::Spam => {
                self.request_spam(spam::SpamTarget::One(row.id.clone()), window, cx);
                return;
            }
            QuickAction::Restore => (
                Verb::Restore,
                m::mail_err_restore(),
                Some(restored_toast(&row, &|_| None)),
            ),
        };
        if toast.is_some() {
            self.advance_past(&row.id, cx);
        }
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let target = row.id.clone();
        let work = cx.global::<Services>().runtime().spawn({
            let core = core.clone();
            let account = account.clone();
            async move { mailbox::act(&core, &account, &target, verb).await }
        });
        if let Some(text) = toast {
            let undo = Undo::Return {
                id: row.id.clone(),
                previous: row.folder.clone(),
            };
            let runtime = cx.global::<Services>().runtime().clone();
            let core = core.clone();
            let account = account.clone();
            Toasts::push(
                window,
                cx,
                Toast::success(text).undo(move |window, cx| {
                    let core = core.clone();
                    let account = account.clone();
                    let undo = undo.clone();
                    let job =
                        runtime.spawn(async move { mailbox::undo(&core, &account, undo).await });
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
            );
        }
        cx.spawn_in(window, async move |_, cx| {
            if !matches!(work.await, Ok(Ok(_))) {
                let _ = cx.update(|window, cx| {
                    Toasts::push(window, cx, Toast::error(failed));
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.deleting.take() else {
            return;
        };
        self.advance_past(&id, cx);
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let job = cx
            .global::<Services>()
            .runtime()
            .spawn(async move { mailbox::delete_forever(&core, &account, &[id]).await });
        cx.spawn_in(window, async move |_, cx| {
            let ok = matches!(job.await, Ok(outcome) if outcome.failed == 0);
            let _ = cx.update(|window, cx| {
                let toast = if ok {
                    Toast::success(m::mail_toast_deleted_forever())
                } else {
                    Toast::error(m::mail_err_delete())
                };
                Toasts::push(window, cx, toast);
            });
        })
        .detach();
        cx.notify();
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        let id = self.account_id.clone();
        let view = self.view.clone();
        self.request(window, cx, async move {
            mailbox::retry(&core, &id, &view).await;
        });
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked_more = true;
        let core = Self::core(cx);
        let id = self.account_id.clone();
        let view = self.view.clone();
        self.request(window, cx, async move {
            mailbox::load_more(&core, &id, &view).await;
        });
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.spin_until = Some(Instant::now() + REFRESH_SPIN);
        let core = Self::core(cx);
        let id = self.account_id.clone();
        let view = self.view.clone();
        self.request(window, cx, async move {
            mailbox::refresh(&core, &id, &[view]).await;
        });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(REFRESH_SPIN).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn flush(&mut self, cx: &mut Context<Self>) {
        self.to_top = true;
        mailbox::flush_pending(&Self::core(cx), &self.account_id, &self.view);
        cx.notify();
    }

    fn refreshing(&self) -> bool {
        self.snapshot.refreshing || self.spin_until.is_some_and(|t| Instant::now() < t)
    }

    fn track_scroll(&mut self, range: &Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top();
        let header = self.layout.header_at(top).filter(|_| {
            self.layout.index_at(top).is_some_and(|i| {
                !matches!(self.layout.items[i], Item::Header(_))
                    || top - self.layout.origins[i] > 0.5
            })
        });
        if header != self.overlay {
            self.overlay = header;
            cx.notify();
        }
        let viewport = thelemail_ui::zoom::unzoom(self.scroll.base_handle().bounds().size.height);
        let near_end = self.layout.height - (top + viewport) < LOAD_AHEAD
            || range.end >= self.layout.items.len();
        let snap = &self.snapshot;
        if near_end
            && snap.loaded
            && !snap.exhausted
            && !snap.loading_more
            && snap.more_error.is_none()
            && !self.asked_more
            && !snap.rows.is_empty()
        {
            self.load_more(window, cx);
        }
        let wanted = self.view.sort == Sort::Newest
            && self.view.active_filters() == 0
            && self.open.is_none()
            && top <= AT_TOP
            && window.is_window_active();
        if self.ticket.is_some() && self.snapshot.loaded && self.auto_flush != Some(wanted) {
            self.auto_flush = Some(wanted);
            mailbox::set_auto_flush(&Self::core(cx), &self.account_id, &self.view, wanted);
        }
    }

    fn render_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        #[cfg(feature = "list-bench")]
        let started = (Instant::now(), bench::allocations());
        self.track_scroll(&range, window, cx);
        let theme = *cx.tokens();
        let list = cx.entity().downgrade();
        let caps = caps_for(&self.folder);
        let now = Instant::now();
        self.fresh
            .retain(|_, at| now.duration_since(*at) < FRESH_FOR);
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let element = match self.layout.items.get(ix).copied() {
                Some(Item::Header(bucket)) => day_header(bucket_label(bucket), theme),
                Some(Item::Row(source)) => self.row_element(source, caps, theme, &list, window, cx),
                Some(Item::Foot) => self.foot_element(theme, window, cx),
                None => div().into_any_element(),
            };
            out.push(element);
        }
        if !self.fresh.is_empty() {
            window.request_animation_frame();
        }
        #[cfg(feature = "list-bench")]
        self.bench.add(
            started.0.elapsed().as_secs_f32() * 1000.0,
            bench::allocations() - started.1,
        );
        out
    }

    #[cfg(feature = "list-bench")]
    fn bench_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(top) = self.bench.frame(self.top(), self.layout.height) {
            self.set_top(top);
            cx.notify();
            let this = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                this.update(cx, |l, cx| l.bench_tick(window, cx)).ok();
            });
        }
    }

    fn row_view(&mut self, row: &MailRow, cx: &App) -> Rc<RowView> {
        if let Some(view) = self.cache.get(row.id.as_str()) {
            return view.clone();
        }
        let names = self
            .names
            .get_or_insert_with(|| Rc::new(Names::of(&Self::core(cx), &self.account_id)))
            .clone();
        let label = |id: &str| names.label(id);
        let folder = |id: &str| names.folder(id);
        let none_member = |_: &str, _: &str| None;
        let hit = self.search_hit(&row.id, cx);
        let view = Rc::new(RowView::new(
            row,
            &row::Context {
                view: &self.folder,
                searching: self.search.is_some(),
                hit: hit.as_deref(),
                account_id: &self.account_id,
                now_ms: self.now_ms,
                style: &self.style,
                labels: &label,
                folder_name: &folder,
                member: &none_member,
            },
        ));
        self.cache.insert(view.id.clone(), view.clone());
        view
    }

    fn row_element(
        &mut self,
        source: Source,
        caps: present::Caps,
        theme: Theme,
        list: &WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = self.snapshot.rows.clone();
        let sticky = self.sticky_row.clone();
        let Some(row) = self.layout.row(source, &rows, sticky.as_ref()) else {
            return div().into_any_element();
        };
        let view = self.row_view(row, cx);
        let caps = if self.search.is_some() {
            caps_for(&row.folder)
        } else {
            caps
        };
        let arrive = self
            .fresh
            .contains_key(row.id.as_str())
            .then(|| ROW_ARRIVE.sample(("arrive", view.key), true, window, cx));
        let hovered = self.hovered.as_ref() == Some(&view.id);
        let state = row::State {
            active: self.open.as_deref() == Some(row.id.as_str()),
            hovered,
            lock: hovered
                .then(|| crate::lifecycle::grace::readonly_tip(&self.account_id, cx))
                .flatten(),
            caps,
            arrive,
            acting: self
                .acting
                .as_ref()
                .filter(|(id, _)| *id == view.id)
                .map(|(_, a)| *a),
            checked: self.selection.contains(&row.id),
            selecting: !self.selection.is_empty(),
            position: rows
                .iter()
                .position(|r| r.id == row.id)
                .map(|at| (at, rows.len())),
        };
        row::render(
            &view,
            state,
            theme,
            list.clone(),
            &self.account_id,
            window,
            cx,
        )
    }

    fn foot_element(
        &mut self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = |t| theme.color(t);
        let snap = &self.snapshot;
        let base = div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .pt(px(18.0))
            .px(px(16.0))
            .pb(px(26.0));
        let text = |s: &'static str| {
            div()
                .font_family(FONT_MONO.name)
                .text_size(px(11.5 * FONT_MONO.size_adjust))
                .text_color(c(ColorToken::FgMuted))
                .child(s)
        };
        let hair = || {
            div()
                .flex_1()
                .max_w(px(60.0))
                .h(px(1.0))
                .bg(c(ColorToken::BorderSoft))
        };
        if snap.more_error.is_some() {
            let this = cx.entity().downgrade();
            return base
                .child(
                    Button::new("mail-list-more-retry")
                        .size(Size::Sm)
                        .label(m::mail_list_load_more_failed())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            this.update(cx, |l, cx| l.load_more(window, cx)).ok();
                        }),
                )
                .into_any_element();
        }
        if snap.loading_more {
            return base
                .child(Spinner::new("mail-list-more", 13.0, c(ColorToken::Primary)))
                .child(text(m::mail_list_loading_more()))
                .into_any_element();
        }
        let _ = window;
        if snap.exhausted && !snap.offline {
            return base
                .child(hair())
                .child(text(m::mail_list_end()))
                .child(hair())
                .into_any_element();
        }
        base.into_any_element()
    }

    pub fn holds_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn title(&self, cx: &App) -> Option<SharedString> {
        let (kind, id) = match &self.folder {
            MailFolder::System(f) => return Some(folders::name(*f).into()),
            MailFolder::Folder(id) => (CollectionKind::Folder, id),
            MailFolder::Label(id) => (CollectionKind::Label, id),
        };
        let entries = Self::core(cx)
            .collections()
            .entries(&self.account_id, kind)?;
        let entry = entries.into_iter().find(|e| e.node.id == *id)?;
        Some(if entry.node.sealed {
            m::mail_collection_locked_name().into()
        } else {
            entry.node.name.into()
        })
    }

    fn unread_count(&self, cx: &App) -> Option<u64> {
        let core = Self::core(cx);
        let counts = core.counts().data(&self.account_id);
        match &self.folder {
            MailFolder::System(folder) => match folders::count(*folder, counts.as_ref(), None) {
                Some((n, folders::Tally::Unread)) => Some(n),
                _ => None,
            },
            MailFolder::Folder(id) => counts?.folders.get(id).map(|c| c.subtree),
            MailFolder::Label(id) => counts?.labels.get(id).map(|c| c.subtree),
        }
        .filter(|n| *n > 0)
    }

    fn body(&mut self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = &self.snapshot;
        if snap.rows.is_empty() && self.sticky_row.is_none() {
            if !snap.loaded && snap.load_error.is_some() {
                let this = cx.entity().downgrade();
                return div()
                    .flex_1()
                    .child(
                        LoadState::error("mail-list-error", m::mail_list_load_failed())
                            .theme(theme)
                            .on_retry(move |_, window, cx| {
                                this.update(cx, |l, cx| l.retry(window, cx)).ok();
                            }),
                    )
                    .into_any_element();
            }
            if !snap.loaded {
                let shown = indicator(
                    "mail-list-skeleton".into(),
                    true,
                    self.view_key.clone(),
                    INDICATOR_MIN,
                    window,
                    cx,
                );
                return div()
                    .flex_1()
                    .when(shown, |el| {
                        el.child(
                            ListSkeleton::new("mail-list-skeleton-rows")
                                .label(m::mail_list_loading())
                                .theme(theme),
                        )
                    })
                    .into_any_element();
            }
            if self.search.is_some() {
                return search_strip::empty(self, theme, cx);
            }
            let filtered = self.view.active_filters() > 0;
            let empty = if filtered {
                let this = cx.entity().downgrade();
                EmptyState::new("mail-list-empty", m::mail_list_nothing_matches())
                    .artwork(Artwork::Search)
                    .description(m::mail_list_filters_none())
                    .action(
                        Button::new("mail-list-clear-filters")
                            .size(Size::Sm)
                            .label(m::mail_list_clear_filters())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |l, cx| {
                                    let mut q = l.query.clone();
                                    q.clear_filters();
                                    q.direct = false;
                                    l.set_query(q, cx);
                                })
                                .ok();
                            }),
                    )
            } else {
                let (artwork, starred) = match &self.folder {
                    MailFolder::System(folder) => {
                        (folders::artwork(*folder), *folder == SystemFolder::Starred)
                    }
                    MailFolder::Folder(_) => (Artwork::Folder, false),
                    MailFolder::Label(_) => (Artwork::Label, false),
                };
                if starred {
                    EmptyState::new("mail-list-empty", m::mail_starred_empty())
                        .description(m::mail_starred_empty_detail())
                } else {
                    let name = self.title(cx).map(|t| t.to_string()).unwrap_or_default();
                    EmptyState::new("mail-list-empty", m::mail_list_folder_empty(name))
                        .description(m::mail_list_empty_detail())
                }
                .artwork(artwork)
            };
            return div().flex_1().child(empty.theme(theme)).into_any_element();
        }
        let sizes = self.layout.sizes.clone();
        let entity = cx.entity();
        let list = v_virtual_list(
            entity,
            "mail-list-rows",
            sizes,
            |this, range, window, cx| this.render_range(range, window, cx),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let overlay = self.overlay.map(|bucket| {
            let bg = theme.color(ColorToken::Bg);
            let mut clear = bg;
            clear.a = 0.0;
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(items::HEADER_HEIGHT))
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(bg, 0.72),
                    linear_color_stop(clear, 1.0),
                ))
                .child(day_header(bucket_label(bucket), theme))
        });
        let bar = Scrollbar::new(&self.scroll)
            .id("mail-list-bar")
            .mode(mode())
            .styles(move |_| styles(&theme));
        div()
            .id("mail-list-scroll")
            .role(Role::ListBox)
            .aria_label(self.title(cx).unwrap_or_default())
            .relative()
            .flex_1()
            .min_h_0()
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(list)
            .children(overlay)
            .child(div().absolute().inset_0().child(bar))
            .into_any_element()
    }

    fn new_pill(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = Self::core(cx)
            .mailbox()
            .pending_for(&self.account_id, &self.view);
        if pending == 0 {
            return None;
        }
        let this = cx.entity().downgrade();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(
                    Strip::new(
                        "mail-list-new",
                        StripTone::Primary,
                        IconName::Up,
                        m::mail_list_new_messages(pending as u64),
                    )
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        this.update(cx, |l, cx| l.flush(cx)).ok();
                    }),
                )
                .into_any_element(),
        )
    }

    fn strips(&mut self, theme: Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if self.folder.is(SystemFolder::Inbox) && !self.snooze_dismissed {
            let back = present::snooze_returned(&self.snapshot.rows, self.now_ms);
            if back > 0 {
                let this = cx.entity().downgrade();
                out.push(
                    Strip::new(
                        "mail-list-snoozed",
                        StripTone::Pine,
                        IconName::Alarm,
                        m::mail_list_snooze_returned(back as u64),
                    )
                    .theme(theme)
                    .dismiss(m::mail_list_dismiss(), move |_, _, cx| {
                        this.update(cx, |l, cx| {
                            l.snooze_dismissed = true;
                            cx.notify();
                        })
                        .ok();
                    })
                    .into_any_element(),
                );
            }
        }
        if self.snapshot.offline {
            out.push(
                Strip::new(
                    "mail-list-offline",
                    StripTone::Muted,
                    IconName::WifiOff,
                    m::mail_list_offline(),
                )
                .theme(theme)
                .into_any_element(),
            );
        } else if self.snapshot.loaded && self.snapshot.load_error.is_some() {
            let this = cx.entity().downgrade();
            out.push(
                Strip::new(
                    "mail-list-refresh-failed",
                    StripTone::Warn,
                    IconName::Warning,
                    m::mail_list_refresh_failed(),
                )
                .theme(theme)
                .action(m::common_retry(), move |_, window, cx| {
                    this.update(cx, |l, cx| l.retry(window, cx)).ok();
                })
                .into_any_element(),
            );
        }
        out
    }

    fn log_paint(&mut self, window: &mut Window) {
        if !(self.snapshot.loaded || !self.snapshot.rows.is_empty()) {
            return;
        }
        let Some(start) = self.entered.take() else {
            return;
        };
        let view = self
            .view_key
            .split("|Q:")
            .next()
            .unwrap_or_default()
            .to_owned();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                tracing::info!(
                    "mail: list {view} painted in {:.1} ms",
                    start.elapsed().as_secs_f64() * 1000.0
                );
            });
        });
    }
}

pub fn restored_toast(row: &MailRow, folder_name: &dyn Fn(&str) -> Option<String>) -> String {
    if let Some(name) = row.folder_id.as_deref().and_then(folder_name) {
        return m::mail_toast_restored_to_folder(name);
    }
    if row.returns_to_archive {
        m::mail_toast_restored_archive().into()
    } else {
        m::mail_toast_restored_inbox().into()
    }
}

fn bucket_label(bucket: DayBucket) -> SharedString {
    let label = match bucket {
        DayBucket::Today => m::mailbox_bucket_today(),
        DayBucket::ThisWeek => m::mailbox_bucket_this_week(),
        DayBucket::Earlier => m::mailbox_bucket_earlier(),
    };
    label.to_uppercase().into()
}

fn day_header(label: SharedString, theme: Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .gap(px(12.0))
        .pt(px(15.0))
        .px(px(15.0))
        .pb(px(8.0))
        .child(
            div()
                .flex_none()
                .font_family(FONT_MONO.name)
                .font_features(tabular())
                .text_size(px(10.5 * FONT_MONO.size_adjust))
                .font_weight(FontWeight(600.0))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .h(px(1.0))
                .border_t_1()
                .border_dashed()
                .border_color(theme.color(ColorToken::BorderStrong)),
        )
        .into_any_element()
}

impl Render for MessageList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        self.sync_route(window, cx);
        self.sync_localization(cx);
        self.refresh_snapshot(cx);
        self.log_paint(window);
        #[cfg(feature = "list-bench")]
        if window.is_window_active() && self.bench.start() {
            let this = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                this.update(cx, |l, cx| l.bench_tick(window, cx)).ok();
            });
        }
        let header = if self.search.is_some() && self.selection.is_empty() {
            search_strip::render(self, theme, cx)
        } else {
            header::render(self, theme, cx)
        };
        let selection_strip = self.selection_strip(theme, window, cx);
        let strips = self.strips(theme, cx);
        let body = self.body(theme, window, cx);
        let pill = self.new_pill(theme, cx);
        let this = cx.entity().downgrade();
        let confirm = ConfirmDialog::new(
            "mail-delete-forever",
            m::mail_delete_title_one(),
            m::mail_delete_confirm(),
        )
        .danger()
        .subtitle(m::mail_delete_body_one())
        .open(self.deleting.is_some())
        .theme(theme)
        .on_confirm({
            let this = this.clone();
            move |window, cx| {
                this.update(cx, |l, cx| l.confirm_delete(window, cx)).ok();
            }
        })
        .on_close(move |_, cx| {
            this.update(cx, |l, cx| {
                l.deleting = None;
                cx.notify();
            })
            .ok();
        });
        let many = self.bulk_delete.as_ref().map_or(0, Vec::len);
        let list = cx.entity().downgrade();
        let consent = spam::consent_dialog(self, theme, cx);
        let confirm_many = ConfirmDialog::new(
            "mail-delete-forever-many",
            m::mail_delete_title_many(many),
            m::mail_delete_confirm(),
        )
        .danger()
        .subtitle(m::mail_delete_body_many())
        .open(self.bulk_delete.is_some())
        .theme(theme)
        .on_confirm({
            let list = list.clone();
            move |window, cx| {
                list.update(cx, |l, cx| l.confirm_bulk_delete(window, cx))
                    .ok();
            }
        })
        .on_close(move |_, cx| {
            list.update(cx, |l, cx| {
                l.bulk_delete = None;
                cx.notify();
            })
            .ok();
        });
        div()
            .id("mail-list")
            .role(Role::Main)
            .key_context("MailList")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.color(ColorToken::Bg))
            .child(header)
            .children(selection_strip)
            .children(strips)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(body)
                    .children(pill),
            )
            .child(confirm)
            .child(confirm_many)
            .children(consent)
    }
}
