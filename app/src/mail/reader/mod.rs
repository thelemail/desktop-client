mod actions;
pub(crate) mod attachments;
mod blitz_body;
mod bodies;
mod find;
mod invite;
mod pdf_view;
mod phase;
mod picker;
mod print;
mod reply;
mod scan_langs;
pub(crate) mod snooze;
mod surface;
mod toolbar;
mod tools;
mod view;
mod viewer;
mod web_body;
#[cfg(target_os = "macos")]
mod web_mac;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, ScrollHandle, StatefulInteractiveElement as _, Styled, Subscription, Task, Window,
    actions, div,
};
use thelemail_core::account::AccountSettings;
use thelemail_core::account::settings::{Localization, ReplyDefault};
use thelemail_core::api::ApiError;
use thelemail_core::mailbox::body::{self, BodyError, Step};
use thelemail_core::mailbox::thread::{self, ThreadView};
use thelemail_core::mailbox::{self, Lookup, MailFolder, MailRow, Verb};
use thelemail_core::trust::MessageTrust;
use thelemail_core::trust::message::{Lookups, derive_with};
use thelemail_core::{Core, CoreEvent};
use thelemail_i18n::dates::DateStyle;
use thelemail_keystore::Broadcast;
use thelemail_render::{InlinePart, InlineParts, RenderOptions};
use thelemail_ui::theme::ActiveTokens;
use thelemail_ui::tokens::ColorToken;

use super::list::MessageList;
use super::names::Names;
use crate::bridge::{self, Hub, HubEvent, Scope, Ticket};
use crate::language::Language;
use crate::nav::navigator;
use crate::router::{AccountPage, MailQuery, Route};
use crate::services::Services;

pub use picker::PickerKind;
pub use reply::ForwardOpen;

actions!(
    thelemail_reader,
    [
        FindInMessage,
        FindNext,
        FindPrevious,
        CloseFind,
        PrintMessage
    ]
);

use phase::{Conversation, Letter, Phase};
use thelemail_ui::load_state::indicator;

const THREAD_SETTLE: Duration = Duration::from_millis(250);
const TICK: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq)]
enum Found {
    Pending,
    Row,
    Missing,
    Failed,
}

#[derive(Debug, Clone)]
enum ThreadState {
    Pending,
    Ready(Rc<ThreadView>),
    Failed,
}

#[derive(Debug, Clone)]
enum TrustState {
    Wanted(Option<Rc<MessageTrust>>),
    Loading(Option<Rc<MessageTrust>>),
    Ready(Rc<MessageTrust>),
    Absent,
    Failed,
}

impl TrustState {
    fn shown(&self) -> Option<Rc<MessageTrust>> {
        match self {
            Self::Wanted(prev) | Self::Loading(prev) => prev.clone(),
            Self::Ready(trust) => Some(trust.clone()),
            Self::Absent | Self::Failed => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum BodyState {
    Loading(Step),
    Ready(body::Body),
    Failed(BodyError),
}

struct Open {
    id: String,
    row: Option<MailRow>,
    found: Found,
    thread: ThreadState,
    thread_tick: u64,
    bodies: HashMap<String, BodyState>,
    trust: HashMap<String, TrustState>,
    expanded: HashSet<String>,
    seeded: bool,
    known: HashSet<String>,
    revealed: bool,
    quoted: HashSet<String>,
    marked: bool,
    want_reply: Option<thelemail_core::compose::reply_recipients::ReplyMode>,
    reply_checked: bool,
    offline: bool,
    started: Instant,
    painted: bool,
    surfaces: HashMap<surface::SurfaceKey, bodies::Mounted>,
    attachments: HashMap<String, attachments::Listing>,
    inline: HashMap<String, Arc<InlineParts>>,
    rsvp: HashMap<(String, String), invite::Rsvp>,
}

impl Open {
    fn new(id: String, row: Option<MailRow>) -> Self {
        Self {
            found: if row.is_some() {
                Found::Row
            } else {
                Found::Pending
            },
            id,
            row,
            thread: ThreadState::Pending,
            thread_tick: 0,
            bodies: HashMap::new(),
            trust: HashMap::new(),
            expanded: HashSet::new(),
            seeded: false,
            known: HashSet::new(),
            revealed: false,
            quoted: HashSet::new(),
            marked: false,
            want_reply: None,
            reply_checked: false,
            offline: false,
            started: Instant::now(),
            painted: false,
            surfaces: HashMap::new(),
            attachments: HashMap::new(),
            inline: HashMap::new(),
            rsvp: HashMap::new(),
        }
    }

    fn thread(&self) -> Option<&ThreadView> {
        match &self.thread {
            ThreadState::Ready(view) => Some(view),
            _ => None,
        }
    }
}

pub struct Reader {
    account_id: String,
    slot: u8,
    list: Entity<MessageList>,
    folder: MailFolder,
    query: MailQuery,
    open: Option<Open>,
    ticket: Option<Ticket>,
    mark: Option<Task<()>>,
    refresh: Option<Task<()>>,
    picker: Option<picker::Picker>,
    style: DateStyle,
    names: Option<Rc<Names>>,
    width: f32,
    stale: bool,
    now_ms: i64,
    scroll: ScrollHandle,
    glide: Option<reply::Glide>,
    reveal_reply: bool,
    heading: FocusHandle,
    web: Option<web_body::WebHost>,
    #[cfg(target_os = "macos")]
    web_waiting: bool,
    web_hover: Option<String>,
    link_pill: Option<String>,
    dock_band: f32,
    find: Option<find::FindBar>,
    printer: Option<print::Printer>,
    tool: Option<tools::Tool>,
    viewer: Option<viewer::Viewer>,
    retired: Vec<Arc<gpui_kit::RenderImage>>,
    reply: Option<reply::ReplyBox>,
    presence: reply::Presence,
    column: Option<f32>,
    neighbours: (Option<String>, Option<String>),
    phase: Phase,
    stage: view::Stage,
    _events: Subscription,
    _route: Subscription,
    _theme: Subscription,
    _language: Subscription,
    _list: Subscription,
    _tick: Task<()>,
}

pub fn new(
    account_id: String,
    slot: u8,
    list: Entity<MessageList>,
    cx: &mut App,
) -> Entity<Reader> {
    cx.new(|cx| Reader::new(account_id, slot, list, cx))
}

fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

impl Reader {
    pub fn focus_heading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            window.focus(&self.heading, cx);
        }
    }

    pub fn menu_target(&self) -> Option<Option<super::menu::OpenRow>> {
        let open = self.open.as_ref()?;
        Some(open.row.as_ref().map(|row| super::menu::OpenRow {
            starred: row.starred,
            unread: row.unread,
        }))
    }

    pub fn caps(&self) -> mailbox::present::Caps {
        mailbox::present::caps_for(&self.folder)
    }

    pub fn star_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        actions::quick(self, mailbox::present::QuickAction::Star, window, cx);
    }

    pub fn toggle_read_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        actions::quick(self, mailbox::present::QuickAction::Read, window, cx);
    }

    pub fn archive_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        actions::quick(self, mailbox::present::QuickAction::Archive, window, cx);
    }

    fn new(
        account_id: String,
        slot: u8,
        list: Entity<MessageList>,
        cx: &mut Context<Self>,
    ) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, cx| match event {
            HubEvent::Core(CoreEvent::MailboxChanged { account_id })
                if *account_id == this.account_id =>
            {
                this.mailbox_changed(cx);
            }
            HubEvent::Core(CoreEvent::CollectionsChanged { account_id })
                if *account_id == this.account_id =>
            {
                this.names = None;
                cx.notify();
            }
            HubEvent::Core(CoreEvent::Keystore(Broadcast::VaultChanged { account_id, .. }))
                if *account_id == this.account_id =>
            {
                this.stale = true;
                cx.notify();
            }
            HubEvent::Core(CoreEvent::TrustChanged { account_id, ids })
                if *account_id == this.account_id =>
            {
                this.trust_changed(ids, cx);
            }
            HubEvent::Core(
                CoreEvent::SettingsChanged { account_id }
                | CoreEvent::DraftsChanged { account_id }
                | CoreEvent::AvatarsChanged { account_id, .. },
            ) if *account_id == this.account_id => cx.notify(),
            HubEvent::Core(CoreEvent::Hint(hint)) => this.presence_hint(hint, cx),
            _ => {}
        });
        let route = cx.observe(&navigator(cx), |_, _, cx| cx.notify());
        let theme = cx.observe_global::<thelemail_ui::theme::Theme>(|_, cx| cx.notify());
        let language = cx.observe_global::<Language>(|this: &mut Self, cx| this.retell_trust(cx));
        let watch = cx.observe(&list, |this: &mut Self, list, cx| {
            let Some(id) = this.open.as_ref().map(|o| o.id.clone()) else {
                return;
            };
            let now = list.read(cx).neighbours(&id);
            if now != this.neighbours {
                this.neighbours = now;
                cx.notify();
            }
        });
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this
                    .update(cx, |this, cx| {
                        this.now_ms = now_ms();
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        #[cfg(target_os = "macos")]
        web_mac::with_rules(|_| {});
        Self {
            account_id,
            slot,
            list,
            folder: MailFolder::INBOX,
            query: MailQuery::default(),
            open: None,
            ticket: None,
            mark: None,
            refresh: None,
            picker: None,
            style: Localization::default().style(),
            names: None,
            width: 0.0,
            stale: false,
            now_ms: now_ms(),
            scroll: ScrollHandle::new(),
            glide: None,
            reveal_reply: false,
            heading: cx.focus_handle(),
            web: None,
            #[cfg(target_os = "macos")]
            web_waiting: false,
            web_hover: None,
            link_pill: None,
            dock_band: 0.0,
            find: None,
            printer: None,
            tool: None,
            viewer: None,
            retired: Vec::new(),
            reply: None,
            presence: reply::Presence::default(),
            column: None,
            neighbours: (None, None),
            phase: Phase::Opening,
            stage: view::Stage::default(),
            _events: events,
            _route: route,
            _theme: theme,
            _language: language,
            _list: watch,
            _tick: tick,
        }
    }

    pub fn set_dock_band(&mut self, band: f32, cx: &mut Context<Self>) {
        if (self.dock_band - band).abs() > 0.5 {
            self.dock_band = band;
            cx.notify();
        }
    }

    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if (self.width - width).abs() > 0.5 {
            self.width = width;
            cx.notify();
        }
    }

    pub fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let shortcut = if forward {
            super::list::keys::Shortcut::Next
        } else {
            super::list::keys::Shortcut::Prev
        };
        self.list
            .update(cx, |list, cx| list.shortcut(shortcut, window, cx));
    }

    fn core(cx: &App) -> Arc<Core> {
        cx.global::<Services>().core().clone()
    }

    fn settings(&self, cx: &App) -> Option<AccountSettings> {
        Self::core(cx)
            .account()
            .settings(&self.account_id)
            .data()
            .cloned()
    }

    fn reply_default(&self, cx: &App) -> ReplyDefault {
        self.settings(cx)
            .map(|s| s.composing.reply_default)
            .unwrap_or(ReplyDefault::Reply)
    }

    fn names(&mut self, cx: &App) -> Rc<Names> {
        self.names
            .get_or_insert_with(|| Rc::new(Names::of(&Self::core(cx), &self.account_id)))
            .clone()
    }

    fn sync_localization(&mut self, cx: &App) {
        let wanted = Self::core(cx).account().date_style(&self.account_id);
        if wanted != self.style {
            self.style = wanted;
        }
    }

    fn sync_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = navigator(cx).read(cx).current().clone();
        let Route::Account {
            page: AccountPage::Mail { folder, id, query },
            ..
        } = route
        else {
            return;
        };
        self.folder = folder;
        self.query = query;
        if self.open.as_ref().map(|o| o.id.as_str()) == id.as_deref() {
            return;
        }
        self.mark = None;
        self.refresh = None;
        self.picker = None;
        self.tool = None;
        self.find = None;
        self.close_viewer(cx);
        self.link_pill = None;
        self.web_hover = None;
        self.drop_reply();
        match id {
            Some(id) => self.start(id, window, cx),
            None => {
                if let Some(mut open) = self.open.take() {
                    for (_, mut mounted) in open.surfaces.drain() {
                        self.retired.extend(mounted.surface.take_images());
                    }
                }
                self.ticket = None;
                self.web = None;
            }
        }
    }

    fn start(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let core = Self::core(cx);
        let row = core.mailbox().find_any(&self.account_id, &id);
        if let Some(mut open) = self.open.take() {
            for (_, mut mounted) in open.surfaces.drain() {
                self.retired.extend(mounted.surface.take_images());
            }
        }
        self.open = Some(Open::new(id.clone(), row));
        self.ticket = Some(bridge::ticket(cx, &self.account_id, Scope::Reader));
        self.scroll
            .set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(0.0)));
        if !self.list.read(cx).holds_focus(window, cx) {
            window.focus(&self.heading, cx);
        }
        self.load(window, cx);
        self.watch_presence(cx);
    }

    fn request<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl std::future::Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(ticket) = self.ticket.clone() else {
            return;
        };
        bridge::request_in(window, cx, ticket, work, apply).detach();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let id = open.id.clone();
        let core = Self::core(cx);
        let account = self.account_id.clone();
        {
            let (core, account, id) = (core.clone(), account.clone(), id.clone());
            self.request(
                window,
                cx,
                async move { thread::cached(&core, &account, &id).await },
                move |this, cached, _, cx| {
                    if let (Some(view), Some(open)) = (cached, this.open.as_mut())
                        && !matches!(open.thread, ThreadState::Ready(_))
                    {
                        open.thread = ThreadState::Ready(Rc::new(view));
                        this.thread_ready(cx);
                    }
                },
            );
        }
        self.request(
            window,
            cx,
            async move {
                let lookup = mailbox::resolve(&core, &account, &id).await;
                let hydrated = match lookup {
                    Lookup::Missing => None,
                    _ => Some(thread::hydrate(&core, &account, &id).await),
                };
                (lookup, hydrated)
            },
            |this, (lookup, hydrated), _, cx| {
                let Some(open) = this.open.as_mut() else {
                    return;
                };
                match lookup {
                    Lookup::Found(row) => {
                        open.row = Some(*row);
                        open.found = Found::Row;
                    }
                    Lookup::Missing => open.found = Found::Missing,
                    Lookup::Error(_) if open.row.is_none() => open.found = Found::Failed,
                    Lookup::Error(_) => {}
                }
                open.offline = matches!(hydrated, Some(Err(ApiError::Network)))
                    || matches!(&hydrated, Some(Ok(Some(view))) if view.from_mirror);
                match hydrated {
                    Some(Ok(Some(view))) => open.thread = ThreadState::Ready(Rc::new(view)),
                    Some(Ok(None)) | None => {}
                    Some(Err(_)) if matches!(open.thread, ThreadState::Ready(_)) => {}
                    Some(Err(_)) => open.thread = ThreadState::Failed,
                }
                if let Some(view) = open.thread() {
                    let root = view.root.clone().unwrap_or_else(|| view.seed.clone());
                    open.thread_tick = Self::core(cx)
                        .mailbox()
                        .thread_tick(&this.account_id, &root);
                }
                this.thread_ready(cx);
            },
        );
    }

    fn reopen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let sealed = open.row.as_ref().is_some_and(MailRow::is_fallback)
            || open
                .thread()
                .is_some_and(|t| t.entries.iter().any(|e| e.row.is_fallback()));
        open.bodies
            .retain(|_, state| !matches!(state, BodyState::Failed(BodyError::Decrypt(_))));
        if sealed {
            self.load(window, cx);
        }
    }

    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut() {
            if open.found == Found::Failed {
                open.found = Found::Pending;
            }
            if matches!(open.thread, ThreadState::Failed) {
                open.thread = ThreadState::Pending;
            }
        }
        self.load(window, cx);
        cx.notify();
    }

    fn thread_ready(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut()
            && let Some(view) = open.thread()
        {
            let entries = view::fold_entries(view);
            if open.seeded {
                let last = entries.len().saturating_sub(1);
                let arrived: Vec<String> = entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, e)| {
                        let id = e.id.as_ref()?;
                        (!open.known.contains(id) && (i == last || (e.unread && !e.me)))
                            .then(|| id.clone())
                    })
                    .collect();
                open.expanded.extend(arrived);
            } else {
                open.seeded = true;
                let focus = thelemail_render::focus_id_of(&entries, Some(&open.id));
                let wanted = thelemail_render::initial_open_ids(&entries, focus);
                open.expanded.extend(wanted);
            }
            open.known = entries.iter().filter_map(|e| e.id.clone()).collect();
        }
        cx.notify();
    }

    fn mailbox_changed(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let core = Self::core(cx);
        if let Some(row) = core.mailbox().find_any(&self.account_id, &open.id) {
            open.row = Some(row);
        }
        for state in open.trust.values_mut() {
            if matches!(state, TrustState::Absent | TrustState::Failed) {
                *state = TrustState::Wanted(None);
            }
        }
        if let Some(view) = open.thread() {
            let root = view.root.clone().unwrap_or_else(|| view.seed.clone());
            let tick = core.mailbox().thread_tick(&self.account_id, &root);
            if tick != open.thread_tick {
                open.thread_tick = tick;
                self.refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(THREAD_SETTLE).await;
                    let _ = this.update(cx, |this, cx| this.refresh_thread(cx));
                }));
            }
        }
        cx.notify();
    }

    fn refresh_thread(&mut self, cx: &mut Context<Self>) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(ticket) = self.ticket.clone() else {
            return;
        };
        let core = Self::core(cx);
        let (account, id) = (self.account_id.clone(), open.id.clone());
        let (tx, rx) = async_channel::bounded(1);
        cx.global::<Services>().runtime().spawn(async move {
            let _ = tx.send(thread::hydrate(&core, &account, &id).await).await;
        });
        let hub = cx.global::<Hub>().0.downgrade();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(view))) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if !bridge::is_current(&hub, &ticket, cx) {
                    return;
                }
                if let Some(open) = this.open.as_mut() {
                    open.thread = ThreadState::Ready(Rc::new(view));
                }
                this.refresh = None;
                this.thread_ready(cx);
            });
        })
        .detach();
    }

    fn visible_bodies(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        if self.hides_conversation() {
            return Vec::new();
        }
        match open.thread() {
            Some(view) if view.entries.len() > 1 => view
                .entries
                .iter()
                .filter(|e| open.expanded.contains(&e.row.id) && !e.row.is_fallback())
                .map(|e| e.row.id.clone())
                .collect(),
            _ => vec![open.id.clone()],
        }
    }

    fn render_options(&self, cx: &App) -> RenderOptions {
        let strip_tracking = self
            .settings(cx)
            .is_none_or(|s| s.privacy.strip_tracking_params);
        RenderOptions {
            strip_tracking,
            utc_offset_seconds: jiff::ZonedDateTime::now().offset().seconds(),
        }
    }

    pub(super) fn add_inline_image(
        &mut self,
        message_id: &str,
        cid: String,
        part: InlinePart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let parts = open.inline.entry(message_id.to_owned()).or_default();
        Arc::make_mut(parts).insert(cid, part);
        if matches!(open.bodies.get(message_id), Some(BodyState::Ready(_))) {
            self.rerender(message_id.to_owned(), window, cx);
        }
    }

    fn rerender(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(extra) = self.open.as_ref().and_then(|o| o.inline.get(&id)).cloned() else {
            return;
        };
        let options = self.render_options(cx);
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let target = id.clone();
        self.request(
            window,
            cx,
            async move { body::load(&core, &account, &target, options, extra).await },
            move |this, loaded, _, cx| {
                if let (Some(open), Ok(body)) = (this.open.as_mut(), loaded)
                    && matches!(open.bodies.get(&id), Some(BodyState::Ready(_)))
                {
                    open.bodies.insert(id, BodyState::Ready(body));
                    cx.notify();
                }
            },
        );
    }

    fn watch_steps(&self, id: String, cx: &mut Context<Self>) -> async_channel::Sender<Step> {
        let (tx, rx) = async_channel::unbounded();
        let opened = self.open.as_ref().map(|open| open.started);
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv().await {
                let kept = this.update(cx, |this, cx| {
                    let Some(open) = this
                        .open
                        .as_mut()
                        .filter(|open| Some(open.started) == opened)
                    else {
                        return false;
                    };
                    if let Some(BodyState::Loading(now)) = open.bodies.get_mut(&id) {
                        *now = step;
                        cx.notify();
                    }
                    true
                });
                if !matches!(kept, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        tx
    }

    fn letter(&mut self) -> Letter {
        let Some(open) = &self.open else {
            return Letter::Loading(Step::Fetching);
        };
        match open.bodies.get(&open.id) {
            None => Letter::Loading(Step::Fetching),
            Some(BodyState::Loading(step)) => Letter::Loading(*step),
            Some(BodyState::Failed(_)) => Letter::Failed,
            Some(BodyState::Ready(_)) => {
                if self
                    .surface_ready(&surface::SurfaceKey::main(&open.id))
                    .unwrap_or(false)
                {
                    Letter::Shown
                } else {
                    Letter::Drawing
                }
            }
        }
    }

    fn conversation(&self) -> Conversation {
        let Some(open) = &self.open else {
            return Conversation::Single;
        };
        let known = open
            .row
            .as_ref()
            .and_then(|row| row.thread_count)
            .is_some_and(|count| count > 1);
        match &open.thread {
            ThreadState::Ready(view) if view.entries.len() > 1 => Conversation::Ready,
            ThreadState::Pending if known => Conversation::Pending,
            _ => Conversation::Single,
        }
    }

    fn sync_phase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.open.as_ref().map(|o| o.id.clone()).unwrap_or_default();
        let (letter, conversation) = (self.letter(), self.conversation());
        let slow = indicator(
            "reader-phase".into(),
            !phase::settled(letter, conversation),
            key,
            Duration::ZERO,
            window,
            cx,
        );
        self.phase = phase::phase(letter, conversation, slow);
    }

    fn ensure_bodies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.visible_bodies();
        let options = self.render_options(cx);
        for id in wanted {
            let Some(open) = self.open.as_mut() else {
                return;
            };
            if open.bodies.contains_key(&id) {
                continue;
            }
            open.bodies
                .insert(id.clone(), BodyState::Loading(Step::Fetching));
            let steps = self.watch_steps(id.clone(), cx);
            let Some(open) = self.open.as_mut() else {
                return;
            };
            let extra = open.inline.get(&id).cloned().unwrap_or_default();
            let used = extra.clone();
            let core = Self::core(cx);
            let account = self.account_id.clone();
            let target = id.clone();
            self.request(
                window,
                cx,
                async move {
                    body::load_watched(&core, &account, &target, options, extra, |step| {
                        let _ = steps.try_send(step);
                    })
                    .await
                },
                move |this, loaded, window, cx| {
                    let Some(open) = this.open.as_mut() else {
                        return;
                    };
                    let ready = loaded.is_ok();
                    let invites = loaded.as_ref().is_ok_and(|b| !b.invites.is_empty());
                    let state = match loaded {
                        Ok(body) => BodyState::Ready(body),
                        Err(err) => BodyState::Failed(err),
                    };
                    open.bodies.insert(id.clone(), state);
                    let stale = open
                        .inline
                        .get(&id)
                        .is_some_and(|parts| !Arc::ptr_eq(parts, &used));
                    if ready && stale {
                        this.rerender(id, window, cx);
                    }
                    if invites {
                        this.ensure_addresses(window, cx);
                    }
                    cx.notify();
                },
            );
        }
    }

    fn trust_ids(&self) -> Vec<String> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        match open.thread() {
            Some(view) if view.entries.len() > 1 => view
                .entries
                .iter()
                .filter(|e| !e.me && !e.row.is_fallback())
                .map(|e| e.row.id.clone())
                .collect(),
            _ => vec![open.id.clone()],
        }
    }

    fn ensure_trust(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for id in self.trust_ids() {
            let Some(open) = self.open.as_mut() else {
                return;
            };
            let prev = match open.trust.get(&id) {
                None => None,
                Some(TrustState::Wanted(prev)) => prev.clone(),
                Some(_) => continue,
            };
            open.trust.insert(id.clone(), TrustState::Loading(prev));
            let core = Self::core(cx);
            let account = self.account_id.clone();
            let target = id.clone();
            self.request(
                window,
                cx,
                async move { derive_with(&core, &account, &target, &mut Lookups::default()).await },
                move |this, derived, _, cx| {
                    let Some(open) = this.open.as_mut() else {
                        return;
                    };
                    let state = match derived {
                        Ok(Some(d)) => TrustState::Ready(Rc::new(d.trust)),
                        Ok(None) => TrustState::Absent,
                        Err(err) => {
                            tracing::warn!("reader: trust for a message failed: {err}");
                            TrustState::Failed
                        }
                    };
                    if !matches!(open.trust.get(&id), Some(TrustState::Wanted(_))) {
                        open.trust.insert(id, state);
                    }
                    cx.notify();
                },
            );
        }
    }

    fn retell_trust(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self
            .open
            .iter()
            .flat_map(|open| open.trust.keys().cloned())
            .collect();
        self.trust_changed(&ids, cx);
    }

    fn trust_changed(&mut self, ids: &[String], cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        for id in ids {
            if let Some(state) = open.trust.get_mut(id) {
                *state = TrustState::Wanted(state.shown());
            }
        }
        cx.notify();
    }

    fn accept_key(&mut self, address: String, pending: crate::mail::trust::Pending, cx: &mut App) {
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let (tx, rx) = async_channel::bounded(1);
        cx.global::<Services>().runtime().spawn(async move {
            let accepted =
                thelemail_core::trust::accept_key_change(&core, &account, &address).await;
            if let Err(stop) = &accepted {
                tracing::warn!("reader: accepting a key change stopped: {stop:?}");
            }
            let _ = tx.send(accepted.is_ok()).await;
        });
        cx.spawn(async move |cx| {
            let accepted = rx.recv().await.unwrap_or(false);
            cx.update(|cx| pending.finish(accepted, cx));
        })
        .detach();
    }

    fn retry_body(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut() {
            open.bodies.remove(id);
        }
        cx.notify();
    }

    fn schedule_mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.marked {
            return;
        }
        let Some(settings) = Self::core(cx)
            .account()
            .settings(&self.account_id)
            .data()
            .cloned()
        else {
            return;
        };
        let Some(row) = open.row.as_ref() else {
            return;
        };
        let others = open
            .thread()
            .map(|t| mailbox::reader::mark_read_targets(&open.id, &t.entries))
            .unwrap_or_default();
        if !row.unread && others.is_empty() {
            return;
        }
        open.marked = true;
        let Some(delay) = settings.mark_read_delay_ms() else {
            return;
        };
        let id = open.id.clone();
        self.mark = Some(cx.spawn_in(window, async move |this, cx| {
            if delay > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
            let _ = this.update_in(cx, |this, window, cx| this.mark_read(&id, window, cx));
        }));
    }

    fn mark_read(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref().map(|o| o.id.as_str()) != Some(id) {
            return;
        }
        let core = Self::core(cx);
        let account = self.account_id.clone();
        let id = id.to_owned();
        cx.global::<Services>().runtime().spawn(async move {
            if core.mailbox().find_any(&account, &id).is_none() {
                return;
            }
            if let Err(err) = mailbox::act(&core, &account, &id, Verb::Read).await {
                tracing::warn!("reader: mark read failed: {err:?}");
            }
        });
    }

    fn set_expanded(&mut self, id: &str, open_it: bool, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut() {
            if open_it {
                open.expanded.insert(id.to_owned());
            } else {
                open.expanded.remove(id);
            }
        }
        cx.notify();
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut() {
            open.revealed = true;
        }
        cx.notify();
    }

    fn expand_all(&mut self, all: bool, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut()
            && let Some(view) = open.thread()
        {
            let ids: Vec<String> = view.entries.iter().map(|e| e.row.id.clone()).collect();
            if all {
                open.revealed = true;
                open.expanded.extend(ids);
            } else {
                let entries = view::fold_entries(view);
                let keep = thelemail_render::focus_id_of(&entries, Some(&open.id));
                open.expanded.clear();
                open.expanded.extend(keep.map(str::to_owned));
            }
        }
        cx.notify();
    }

    fn toggle_quoted(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(open) = self.open.as_mut()
            && !open.quoted.remove(id)
        {
            open.quoted.insert(id.to_owned());
        }
        cx.notify();
    }

    fn back_to_folder(&mut self, cx: &mut Context<Self>) {
        let route = Route::Account {
            slot: self.slot,
            page: AccountPage::Mail {
                folder: self.folder.clone(),
                id: None,
                query: self.query.clone(),
            },
        };
        navigator(cx).update(cx, |nav, cx| nav.replace(route, cx));
    }

    fn log_paint(&mut self, window: &mut Window) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        if open.painted || !matches!(open.bodies.get(&open.id), Some(BodyState::Ready(_))) {
            return;
        }
        open.painted = true;
        let start = open.started;
        let cached = matches!(open.thread, ThreadState::Ready(ref v) if v.from_mirror);
        window.on_next_frame(move |_, _| {
            tracing::info!(
                "reader: body painted in {:.1} ms (cached thread {cached})",
                start.elapsed().as_secs_f64() * 1000.0
            );
        });
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_localization(cx);
        self.sync_route(window, cx);
        if std::mem::take(&mut self.stale) && self.open.is_some() {
            self.reopen(window, cx);
        }
        self.ensure_bodies(window, cx);
        self.ensure_attachments(window, cx);
        self.ensure_trust(window, cx);
        self.sync_phase(window, cx);
        if self.open.as_ref().is_some_and(|o| !o.marked) {
            self.schedule_mark(window, cx);
        }
        self.log_paint(window);
        self.ensure_reply(window, cx);
        self.sync_reply(cx);
        self.step_reveal(window);
        self.step_glide(window, cx);
        self.unmount_hidden();
        self.drop_retired(window, cx);
        let theme = *cx.tokens();
        let content = if self.hides_conversation() {
            div().into_any_element()
        } else {
            view::render(self, theme, window, cx)
        };
        let content = self.workspace(content, theme);
        let viewer = viewer::render(self, theme, window, cx);
        let tool = tools::render(self, theme, cx);
        web_body::frame(self, theme, window, cx);
        div()
            .id("mail-reader")
            .role(gpui_kit::Role::Region)
            .aria_label(thelemail_i18n::m::desktop_menu_message())
            .key_context("MailReader")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.color(ColorToken::Bg))
            .on_action(cx.listener(|this, _: &CloseFind, window, cx| {
                this.close_find(window, cx);
            }))
            .capture_action(
                cx.listener(|this, _: &gpui_kit::base::input::Copy, window, cx| {
                    if gpui_kit::base::TextSelection::has_selection(window, cx)
                        || !this.copy_selection(cx)
                    {
                        cx.propagate();
                    }
                }),
            )
            .child(content)
            .children(viewer)
            .children(tool)
    }
}
