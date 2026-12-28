pub(crate) mod banners;
pub(crate) mod collections;
pub(crate) mod compose;
mod drafts_view;
mod folders;
pub(crate) mod list;
mod menu;
mod names;
mod picker;
mod queue;
pub(crate) mod reader;
mod scheduled_view;
mod search;
pub(crate) mod send;
mod sidebar;
mod top_bar;
pub(crate) mod trust;

use std::time::Instant;
use thelemail_ui::zoom::px;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StyleRefinement, Styled,
    Subscription, Window, actions, div,
};
use thelemail_core::account::{self, AccountSettings};
use thelemail_core::compose::reply_recipients::ReplyMode;
use thelemail_core::domains::store as domains_store;
use thelemail_core::mailbox::present::BulkAction;
use thelemail_core::{
    CoreEvent, addresses, collections as core_collections, counts, drafts, scheduled,
};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::layout::nav_is_drawer;
use thelemail_ui::overlay::Drawer;
use thelemail_ui::split::{PaneChange, PaneDivider, list_width, stored_width};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

use crate::bridge::{Hub, HubEvent};
use crate::nav::navigator;
use crate::router::{AccountPage, MailFolder, Route, SystemFolder};
use crate::services::Services;
use crate::switcher::AccountSwitcher;

pub use sidebar::{RAIL_SPAN, RAIL_WIDTH};

#[derive(Debug, Clone, PartialEq, gpui_kit::Action)]
#[action(namespace = thelemail_mail, no_json)]
pub struct ComposeMailto {
    pub mailto: thelemail_render::Mailto,
    pub from: Option<String>,
}

actions!(
    thelemail_mail,
    [
        NewMessage,
        OpenMovePicker,
        OpenLabelPicker,
        Reply,
        ReplyAll,
        Forward,
        Archive,
        ToggleStar,
        ToggleRead,
        ToggleSidebar
    ]
);

pub struct MailShell {
    account_id: String,
    slot: u8,
    switcher: Entity<AccountSwitcher>,
    collections: Entity<collections::CollectionsPane>,
    search: Entity<InputState>,
    search_box: Entity<search::SearchBox>,
    list: Entity<list::MessageList>,
    reader: Entity<reader::Reader>,
    compose: Entity<compose::ComposeHost>,
    drafts: Entity<drafts_view::DraftsView>,
    scheduled: Entity<scheduled_view::ScheduledView>,
    focus: FocusHandle,
    placeholder: SharedString,
    drawer: bool,
    sidebar: bool,
    show_more: Option<bool>,
    composed: usize,
    list_width: Option<f32>,
    dragging: Option<f32>,
    cold: Option<Instant>,
    banners: banners::Stack,
    _events: Subscription,
    _search: [Subscription; 2],
}

pub fn new(
    account_id: String,
    slot: u8,
    switcher: Entity<AccountSwitcher>,
    cold: Option<Instant>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MailShell> {
    cx.new(|cx| MailShell::new(account_id, slot, switcher, cold, window, cx))
}

impl MailShell {
    fn new(
        account_id: String,
        slot: u8,
        switcher: Entity<AccountSwitcher>,
        cold: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder: SharedString = m::mail_search_placeholder().into();
        let search = {
            let placeholder = placeholder.clone();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            let HubEvent::Core(event) = event else {
                return;
            };
            if matches!(
                event,
                CoreEvent::ClientUpdateRequired | CoreEvent::PolicyChanged
            ) {
                cx.notify();
                return;
            }
            let id = match event {
                CoreEvent::CountsChanged { account_id }
                | CoreEvent::DraftsChanged { account_id }
                | CoreEvent::ScheduledChanged { account_id }
                | CoreEvent::ProfileChanged { account_id }
                | CoreEvent::SettingsChanged { account_id }
                | CoreEvent::BillingChanged { account_id }
                | CoreEvent::DomainsChanged { account_id }
                | CoreEvent::AddressesChanged { account_id } => account_id,
                _ => return,
            };
            if *id == this.account_id {
                cx.notify();
            }
        });
        let collections = collections::new(account_id.clone(), slot, cx.weak_entity(), window, cx);
        let list = list::new(account_id.clone(), slot, cx);
        let search_box = search::new(account_id.clone(), search.clone(), window, cx);
        let search_events = [
            cx.subscribe_in(&search_box, window, Self::on_search),
            cx.subscribe_in(&list, window, Self::on_list),
        ];
        let reader = reader::new(account_id.clone(), slot, list.clone(), cx);
        let focus = cx.focus_handle();
        let compose = compose::new(account_id.clone(), focus.clone(), cx);
        let drafts = drafts_view::new(account_id.clone(), search.clone(), compose.clone(), cx);
        let scheduled = scheduled_view::new(account_id.clone(), search.clone(), cx);
        window.focus(&focus, cx);
        let stored = cx.global::<Services>().core().settings().current();
        let list_width = stored_width(stored.mail_list_width);
        let shell = Self {
            account_id,
            slot,
            switcher,
            collections,
            search,
            search_box,
            list,
            reader,
            compose,
            drafts,
            scheduled,
            focus,
            placeholder,
            drawer: false,
            sidebar: stored.sidebar,
            show_more: None,
            composed: 0,
            list_width,
            dragging: None,
            cold,
            banners: banners::Stack::default(),
            _events: events,
            _search: search_events,
        };
        shell.load(cx);
        shell
    }

    pub fn is_for(&self, account_id: &str, slot: u8) -> bool {
        self.account_id == account_id && self.slot == slot
    }

    fn load(&self, cx: &mut Context<Self>) {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let id = self.account_id.clone();
        services.runtime().spawn(async move {
            let account = core.account();
            let profile = matches!(account.profile(&id), Resource::NotLoaded);
            let settings = matches!(account.settings(&id), Resource::NotLoaded);
            let billing = matches!(account.subscription(&id), Resource::NotLoaded);
            let workspace = matches!(core.addresses().settings(&id), Resource::NotLoaded);
            let domains = matches!(core.domains().list(&id), Resource::NotLoaded);
            tokio::join!(
                counts::load(&core, &id),
                core_collections::load(&core, &id),
                drafts::load(&core, &id),
                scheduled::load(&core, &id),
                async {
                    if profile {
                        account::load_profile(&core, &id).await;
                    }
                },
                async {
                    if settings {
                        account::load_settings(&core, &id).await;
                    }
                },
                async {
                    if billing {
                        account::load_billing(&core, &id).await;
                    }
                },
                async {
                    if workspace {
                        addresses::manage::load(&core, &id).await;
                    }
                    if domains {
                        domains_store::load(&core, &id).await;
                    }
                },
            );
        });
    }

    fn settings(&self, cx: &App) -> Option<AccountSettings> {
        cx.global::<Services>()
            .core()
            .account()
            .settings(&self.account_id)
            .data()
            .cloned()
    }

    fn show_more(&self, cx: &App) -> bool {
        self.show_more
            .unwrap_or_else(|| self.settings(cx).is_some_and(|s| s.mail_sidebar.show_more))
    }

    fn toggle_more(&mut self, cx: &mut Context<Self>) {
        let next = !self.show_more(cx);
        self.show_more = Some(next);
        let core = cx.global::<Services>().core().clone();
        if let Some(settings) = self.settings(cx) {
            let mut sidebar = settings.mail_sidebar;
            sidebar.show_more = next;
            let id = self.account_id.clone();
            cx.global::<Services>()
                .runtime()
                .spawn(async move { account::persist_mail_sidebar(&core, &id, sidebar) });
        }
        cx.notify();
    }

    fn open_folder(&mut self, folder: MailFolder, cx: &mut Context<Self>) {
        self.drawer = false;
        let route = Route::mail(self.slot, folder);
        navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
        cx.notify();
    }

    fn open_route(&mut self, route: Route, cx: &mut Context<Self>) {
        self.drawer = false;
        navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
        cx.notify();
    }

    fn set_drawer(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.drawer != open {
            self.drawer = open;
            cx.notify();
        }
    }

    fn toggle_sidebar(&mut self, narrow: bool, cx: &mut Context<Self>) {
        if narrow {
            self.set_drawer(!self.drawer, cx);
            return;
        }
        self.sidebar = !self.sidebar;
        let shown = self.sidebar;
        let core = cx.global::<Services>().core().clone();
        cx.global::<Services>().runtime().spawn_blocking(move || {
            if core.settings().edit(|s| s.sidebar = shown)
                && let Err(err) = core.settings().save()
            {
                tracing::warn!("mail: sidebar state not saved: {err}");
            }
        });
        cx.notify();
    }

    fn message_target(&self, cx: &App) -> (menu::Available, crate::menus::MessageState) {
        let reader = self.reader.read(cx);
        let list = self.list.read(cx);
        let target = if list.selecting() {
            menu::Target::Selection {
                matching: list.matching(),
                open: reader.menu_target().is_some(),
            }
        } else {
            match reader.menu_target() {
                Some(row) => menu::Target::Open(row),
                None => menu::Target::Nothing,
            }
        };
        menu::available(reader.caps(), target)
    }

    fn bulk(&mut self, action: BulkAction, window: &mut Window, cx: &mut Context<Self>) {
        self.list
            .update(cx, |list, cx| list.bulk(action, window, cx));
    }

    fn change_width(&mut self, change: PaneChange, commit: bool, cx: &mut Context<Self>) {
        match change {
            PaneChange::Set(width) if !commit => self.dragging = Some(width),
            PaneChange::Set(width) => {
                self.dragging = None;
                self.list_width = Some(width);
                save_width(Some(width.round() as u32), cx);
            }
            PaneChange::Reset => {
                self.dragging = None;
                self.list_width = None;
                save_width(None, cx);
            }
        }
        cx.notify();
    }

    fn on_search(
        &mut self,
        _: &Entity<search::SearchBox>,
        event: &search::SearchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            search::SearchEvent::Commit(text) => self.commit_search(text, window, cx),
            search::SearchEvent::Open(row) => {
                cx.global::<Services>()
                    .core()
                    .mailbox()
                    .pin(&self.account_id, Some(row.as_ref().clone()));
                let id = row.id.clone();
                self.list.update(cx, |l, cx| l.open(&id, window, cx));
            }
            search::SearchEvent::Escape => {
                self.search_box.update(cx, |b, cx| b.clear(window, cx));
                self.commit_search("", window, cx);
                window.focus(&self.focus, cx);
            }
        }
    }

    fn on_list(
        &mut self,
        _: &Entity<list::MessageList>,
        event: &list::ListEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            list::ListEvent::Search(text) => {
                self.search_box.update(cx, |b, cx| b.show(text, window, cx));
                self.commit_search(text, window, cx);
            }
            list::ListEvent::Read => {
                self.reader.update(cx, |r, cx| r.focus_heading(window, cx));
            }
        }
    }

    fn commit_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.trim();
        self.list.update(cx, |l, cx| {
            let next = (!text.is_empty()).then(|| list::Committed {
                text: text.to_owned(),
                sort: l.search().map_or(list::SearchSort::Relevance, |c| c.sort),
            });
            l.set_search(next, window, cx);
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.reader.read(cx).reply_workspace() || self.compose.read(cx).covers() {
            return;
        }
        let contexts = window.context_stack();
        if list::keys::blocked(
            contexts
                .iter()
                .filter_map(|c| c.primary())
                .map(|p| p.key.as_ref()),
        ) {
            return;
        }
        let stroke = &event.keystroke;
        if stroke.key == "/"
            && !stroke.modifiers.control
            && !stroke.modifiers.platform
            && !stroke.modifiers.alt
        {
            cx.stop_propagation();
            window.prevent_default();
            self.search_box.update(cx, |b, cx| b.focus(window, cx));
            return;
        }
        let mods = list::keys::Mods {
            control: stroke.modifiers.control,
            platform: stroke.modifiers.platform,
            alt: stroke.modifiers.alt,
            shift: stroke.modifiers.shift,
            secondary: stroke.modifiers.secondary(cx),
        };
        let route = navigator(cx).read(cx).current().clone();
        let has_open = matches!(
            route,
            Route::Account {
                page: AccountPage::Mail { id: Some(_), .. },
                ..
            }
        );
        let selecting = self.list.read(cx).selecting();
        let Some(shortcut) = list::keys::shortcut(&stroke.key, mods, has_open, selecting) else {
            return;
        };
        if single_pane(current_folder(&route).as_ref()) {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        self.list
            .update(cx, |list, cx| list.shortcut(shortcut, window, cx));
    }

    fn sync_placeholder(&mut self, wanted: SharedString, window: &mut Window, cx: &mut App) {
        if self.placeholder == wanted {
            return;
        }
        self.placeholder = wanted.clone();
        self.search_box
            .update(cx, |b, _| b.set_label(wanted.clone()));
        self.search
            .update(cx, |state, cx| state.set_placeholder(wanted, window, cx));
    }
}

fn data_ready(core: &thelemail_core::Core, account_id: &str) -> bool {
    core.counts().data(account_id).is_some()
}

fn save_width(width: Option<u32>, cx: &mut App) {
    let core = cx.global::<Services>().core().clone();
    cx.global::<Services>().runtime().spawn_blocking(move || {
        if core.settings().edit(|s| s.mail_list_width = width)
            && let Err(err) = core.settings().save()
        {
            tracing::warn!("mail: list width not saved: {err}");
        }
    });
}

fn current_folder(route: &Route) -> Option<MailFolder> {
    match route {
        Route::Account {
            page: AccountPage::Mail { folder, .. },
            ..
        } => Some(folder.clone()),
        _ => None,
    }
}

fn single_pane(folder: Option<&MailFolder>) -> bool {
    matches!(
        folder,
        Some(MailFolder::System(
            SystemFolder::Drafts | SystemFolder::Scheduled
        ))
    )
}

fn placeholder_for(folder: Option<&MailFolder>, address: Option<&str>, accounts: usize) -> String {
    match folder {
        Some(MailFolder::System(SystemFolder::Drafts)) => m::mail_search_drafts().into(),
        Some(MailFolder::System(SystemFolder::Scheduled)) => m::mail_search_scheduled().into(),
        _ => match address {
            Some(address) if accounts > 1 => m::mail_search_in_account(address),
            _ => m::mail_search_placeholder().into(),
        },
    }
}

impl Render for MailShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let route = navigator(cx).read(cx).current().clone();
        let folder = current_folder(&route);
        let viewport = thelemail_ui::zoom::unzoom(window.viewport_size().width);
        let narrow = nav_is_drawer(viewport);
        if !narrow && self.drawer {
            self.drawer = false;
        }
        let core = cx.global::<Services>().core().clone();
        let profile = core.account().profile(&self.account_id).data().cloned();
        let accounts = core.accounts().list().len();
        let wanted = placeholder_for(
            folder.as_ref(),
            profile.as_ref().map(|p| p.email.as_str()),
            accounts,
        );
        self.sync_placeholder(wanted.into(), window, cx);
        let searchable = !single_pane(folder.as_ref());
        self.search_box
            .update(cx, |b, cx| b.set_enabled(searchable, cx));

        if data_ready(&core, &self.account_id)
            && let Some(start) = self.cold.take()
        {
            window.on_next_frame(move |window, _| {
                window.on_next_frame(move |_, _| {
                    tracing::info!(
                        "mail: frame painted in {:.1} ms",
                        start.elapsed().as_secs_f64() * 1000.0
                    );
                });
            });
        }
        let data = sidebar::Data {
            folder: folder.clone(),
            counts: core.counts().data(&self.account_id),
            scheduled: core.scheduled().count(&self.account_id),
            storage: core
                .account()
                .subscription(&self.account_id)
                .data()
                .and_then(|s| Some((s.storage_bytes_used.unwrap_or(0), s.storage_bytes_limit?)))
                .filter(|(_, limit)| *limit > 0),
            show_more: self.show_more(cx),
            composed: self.composed,
            touch: narrow,
            lock: crate::lifecycle::grace::readonly_tip(&self.account_id, cx),
        };
        let rail = sidebar::render(
            data,
            self.switcher.clone(),
            self.collections.clone(),
            theme,
            window,
            cx,
        );

        let top = top_bar::render(
            top_bar::Data {
                narrow,
                rail: !narrow && self.sidebar,
                drawer_open: self.drawer,
                slot: self.slot,
            },
            &self.search_box,
            theme,
            window,
            cx,
        );

        let banners = self.banners.render(
            banners::collect(&self.account_id, self.slot, cx),
            theme,
            window,
            cx,
        );

        let rail_shown = !narrow && self.sidebar;
        let host = viewport
            - if rail_shown {
                RAIL_SPAN + sidebar::RAIL_INSET
            } else if narrow {
                0.0
            } else {
                sidebar::RAIL_INSET * 2.0
            };
        let body = body(self, folder.as_ref(), host, theme, cx);
        let this = cx.entity().downgrade();
        let (inline, drawn) = if narrow {
            (None, Some(rail))
        } else {
            (
                rail_shown.then(|| {
                    div()
                        .flex_none()
                        .h_full()
                        .px(px(sidebar::RAIL_INSET))
                        .pb(px(sidebar::RAIL_INSET))
                        .child(rail)
                }),
                None,
            )
        };
        let drawer_open = self.drawer;
        let (on, message) = self.message_target(cx);
        crate::menus::sync_message(message, cx);
        crate::menus::sync_sidebar(if narrow { self.drawer } else { self.sidebar }, cx);
        let selecting = self.list.read(cx).selecting();
        div()
            .id("mail-app")
            .key_context("MailApp")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(move |this, _: &ToggleSidebar, _, cx| {
                this.toggle_sidebar(narrow, cx);
            }))
            .when(on.open, |el| {
                el.on_action(cx.listener(|this, _: &reader::FindInMessage, window, cx| {
                    this.reader.update(cx, |r, cx| r.open_find(window, cx));
                }))
                .on_action(cx.listener(|this, _: &reader::FindNext, window, cx| {
                    this.reader
                        .update(cx, |r, cx| r.step_find(true, window, cx));
                }))
                .on_action(cx.listener(|this, _: &reader::FindPrevious, window, cx| {
                    this.reader
                        .update(cx, |r, cx| r.step_find(false, window, cx));
                }))
                .on_action(cx.listener(
                    |this, _: &reader::PrintMessage, window, cx| {
                        this.reader.update(cx, |r, cx| r.print_message(window, cx));
                    },
                ))
            })
            .on_action(cx.listener(|this, _: &NewMessage, window, cx| {
                this.composed += 1;
                cx.notify();
                this.compose
                    .update(cx, |host, cx| host.open_new(None, None, window, cx));
            }))
            .on_action(cx.listener(|this, action: &ComposeMailto, window, cx| {
                let prefill = action.mailto.clone();
                let from = action.from.clone();
                this.compose.update(cx, |host, cx| {
                    host.open_new(Some(prefill), from, window, cx)
                });
            }))
            .when(on.reply, |el| {
                el.on_action(cx.listener(|this, _: &Reply, window, cx| {
                    this.reader
                        .update(cx, |r, cx| r.reply(ReplyMode::Reply, window, cx));
                }))
                .on_action(cx.listener(|this, _: &ReplyAll, window, cx| {
                    this.reader
                        .update(cx, |r, cx| r.reply(ReplyMode::All, window, cx));
                }))
                .on_action(cx.listener(|this, _: &Forward, window, cx| {
                    match this.reader.read(cx).forward_target(cx) {
                        Some(reader::ForwardOpen::Draft(id)) => this
                            .compose
                            .update(cx, |host, cx| host.open_draft(id, window, cx)),
                        Some(reader::ForwardOpen::Fresh(start)) => this
                            .compose
                            .update(cx, |host, cx| host.open_forward(*start, window, cx)),
                        None => {}
                    }
                }))
            })
            .when(on.archive, |el| {
                el.on_action(cx.listener(move |this, _: &Archive, window, cx| {
                    if selecting {
                        this.bulk(BulkAction::Archive, window, cx);
                    } else {
                        this.reader.update(cx, |r, cx| r.archive_open(window, cx));
                    }
                }))
            })
            .when(on.moves, |el| {
                el.on_action(cx.listener(move |this, _: &OpenMovePicker, window, cx| {
                    if selecting {
                        this.bulk(BulkAction::Move, window, cx);
                    } else {
                        this.reader.update(cx, |r, cx| {
                            r.open_picker(reader::PickerKind::Move, None, window, cx)
                        });
                    }
                }))
            })
            .when(on.labels, |el| {
                el.on_action(cx.listener(move |this, _: &OpenLabelPicker, window, cx| {
                    if selecting {
                        this.bulk(BulkAction::Labels, window, cx);
                    } else {
                        this.reader.update(cx, |r, cx| {
                            r.open_picker(reader::PickerKind::Label, None, window, cx)
                        });
                    }
                }))
            })
            .when(on.star, |el| {
                el.on_action(cx.listener(|this, _: &ToggleStar, window, cx| {
                    this.reader.update(cx, |r, cx| r.star_open(window, cx));
                }))
            })
            .when(on.read, |el| {
                el.on_action(cx.listener(move |this, _: &ToggleRead, window, cx| {
                    if selecting {
                        this.bulk(BulkAction::Read, window, cx);
                    } else {
                        this.reader
                            .update(cx, |r, cx| r.toggle_read_open(window, cx));
                    }
                }))
            })
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.color(ColorToken::BgSunken))
            .child(top)
            .child(
                div().flex_1().min_h_0().flex().children(inline).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .children(banners)
                        .child(
                            div()
                                .id("mail-body")
                                .on_scroll(cx.listener(|this, _, _, _| this.banners.scrolled()))
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .flex()
                                .mr(px(sidebar::RAIL_INSET))
                                .mb(px(sidebar::RAIL_INSET))
                                .when(!rail_shown, |el| el.ml(px(sidebar::RAIL_INSET)))
                                .overflow_hidden()
                                .bg(theme.color(ColorToken::Bg))
                                .child(body)
                                .child(self.compose.clone())
                                .child(thelemail_ui::squircle::mask(
                                    sidebar::RAIL_RADIUS,
                                    theme.color(ColorToken::BgSunken),
                                )),
                        ),
                ),
            )
            .when_some(drawn, move |el, rail| {
                el.child(
                    Drawer::new("mail-drawer", RAIL_WIDTH)
                        .open(drawer_open)
                        .label(m::mail_sidebar_navigation())
                        .theme(theme)
                        .on_close(move |_, cx| {
                            this.update(cx, |this, cx| this.set_drawer(false, cx)).ok();
                        })
                        .child(rail),
                )
            })
    }
}

pub(crate) fn open_latest_release() {
    if let Err(err) =
        thelemail_core::shell::open_external(&thelemail_core::updates::latest_release_url())
    {
        tracing::warn!("mail: the release page did not open: {err}");
    }
}

fn body(
    shell: &MailShell,
    folder: Option<&MailFolder>,
    host: f32,
    theme: Theme,
    cx: &mut Context<MailShell>,
) -> AnyElement {
    let pane = || div().h_full();
    let width = shell
        .dragging
        .unwrap_or_else(|| list_width(shell.list_width, host));
    let (left, right) = match folder {
        Some(MailFolder::System(SystemFolder::Drafts)) => (
            shell.drafts.clone().into_any_element(),
            queue::side(
                "drafts-side",
                IconName::Drafts,
                m::mail_drafts_side(),
                theme,
            ),
        ),
        Some(MailFolder::System(SystemFolder::Scheduled)) => (
            shell.scheduled.clone().into_any_element(),
            queue::side(
                "scheduled-side",
                IconName::ScheduledSend,
                m::mail_scheduled_side(),
                theme,
            ),
        ),
        _ if shell.reader.read(cx).reply_workspace() => {
            let band = shell.compose.read(cx).dock_band();
            shell.reader.update(cx, |reader, cx| {
                reader.set_width(host, cx);
                reader.set_dock_band(band, cx);
            });
            return div()
                .id("mail-body")
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .child(pane().flex_1().min_w_0().child(shell.reader.clone()))
                .into_any_element();
        }
        _ => {
            shell.list.update(cx, |list, _| list.set_width(width));
            let band = shell.compose.read(cx).dock_band();
            shell.reader.update(cx, |reader, cx| {
                reader.set_width(host - width, cx);
                reader.set_dock_band(band, cx);
            });
            (
                AnyView::from(shell.list.clone())
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
                AnyView::from(shell.reader.clone())
                    .cached(StyleRefinement::default().size_full())
                    .into_any_element(),
            )
        }
    };
    let this = cx.entity().downgrade();
    div()
        .id("mail-body")
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .child(
            pane()
                .flex_none()
                .w(px(width))
                .border_r_1()
                .border_color(theme.color(ColorToken::BorderSoft))
                .child(left),
        )
        .child(pane().flex_1().min_w_0().child(right))
        .child(
            PaneDivider::new("mail-pane-divider", width, host)
                .label(m::mail_pane_resize())
                .theme(theme)
                .on_change(move |change, commit, _, cx| {
                    this.update(cx, |this, cx| this.change_width(change, commit, cx))
                        .ok();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_and_scheduled_have_no_reader_pane() {
        assert!(single_pane(Some(&MailFolder::System(SystemFolder::Drafts))));
        assert!(single_pane(Some(&MailFolder::System(
            SystemFolder::Scheduled
        ))));
        assert!(!single_pane(Some(&MailFolder::System(SystemFolder::Inbox))));
        assert!(!single_pane(None));
    }

    #[test]
    fn the_search_placeholder_names_the_view_and_the_account() {
        let inbox = MailFolder::System(SystemFolder::Inbox);
        assert_eq!(
            placeholder_for(Some(&inbox), Some("nora@thelemail.test"), 1),
            m::mail_search_placeholder()
        );
        assert_eq!(
            placeholder_for(Some(&inbox), Some("nora@thelemail.test"), 2),
            m::mail_search_in_account("nora@thelemail.test")
        );
        assert_eq!(
            placeholder_for(Some(&MailFolder::System(SystemFolder::Drafts)), None, 3),
            m::mail_search_drafts()
        );
    }
}
