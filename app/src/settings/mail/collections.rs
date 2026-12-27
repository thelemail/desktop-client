use std::collections::HashSet;
use std::future::Future;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::ops::{self, CollectionError, Edit};
use thelemail_core::collections::rules::ambiguous_names;
use thelemail_core::collections::tree::{CollectionEntry, move_among_siblings, sibling_ids};
use thelemail_core::{CoreEvent, collections};
use thelemail_i18n::m;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::overlay::{
    Align, ContextMenu, DropdownMenu, MenuEntry, Placement, Toast, Toasts,
};
use thelemail_ui::settings::{SettingsCard, SettingsNote};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::bridge::{Hub, HubEvent};
use crate::mail::collections::create::{CreateEvent, CreateForm};
use crate::mail::collections::dialogs::DialogEvent;
use crate::mail::collections::manage::{
    DialogKind, DialogSlot, Manage, create_item, favorite_item, manage_items,
};
use crate::mail::collections::text::error_text;
use crate::services::Services;
use crate::settings::page::page;

const MENU_WIDTH: f32 = 240.0;
const INDENT: f32 = 18.0;
const MAX_INDENT_DEPTH: usize = 8;
const ICON: f32 = 14.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    Pending,
    Failed,
    Ready,
}

struct Creating {
    kind: CollectionKind,
    form: Entity<CreateForm>,
    _sub: Subscription,
}

pub struct Collections {
    account_id: String,
    dialogs: DialogSlot,
    creating: Option<Creating>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(account_id: String, cx: &mut App) -> Entity<Collections> {
    cx.new(|cx| Collections::new(account_id, cx))
}

fn kind_key(kind: &CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Label => "labels",
        _ => "folders",
    }
}

fn is_label(kind: &CollectionKind) -> bool {
    *kind == CollectionKind::Label
}

impl Collections {
    fn new(account_id: String, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let changes = cx.subscribe(&hub, |this: &mut Self, _, event, cx| {
            if let HubEvent::Core(CoreEvent::CollectionsChanged { account_id }) = event
                && *account_id == this.account_id
            {
                cx.notify();
            }
        });
        let core = cx.global::<Services>().core().clone();
        let account = account_id.clone();
        cx.global::<Services>()
            .runtime()
            .spawn(async move { collections::ensure(&core, &account).await });
        Self {
            account_id,
            dialogs: DialogSlot::default(),
            creating: None,
            _subscriptions: vec![changes],
        }
    }

    fn load(&self, cx: &App) -> Load {
        let store = cx.global::<Services>().core().collections();
        match store.get(&self.account_id) {
            Resource::Failed { data: None, .. } => Load::Failed,
            Resource::Loaded(_) | Resource::Refreshing(_) | Resource::Failed { .. }
                if !store.names_pending(&self.account_id) =>
            {
                Load::Ready
            }
            _ => Load::Pending,
        }
    }

    fn entries(&self, kind: CollectionKind, cx: &App) -> Vec<CollectionEntry> {
        cx.global::<Services>()
            .core()
            .collections()
            .entries(&self.account_id, kind)
            .unwrap_or_default()
    }

    fn retry(&self, cx: &App) {
        let core = cx.global::<Services>().core().clone();
        let _guard = cx.global::<Services>().runtime().enter();
        collections::refresh(&core, &self.account_id);
    }

    fn act(
        &mut self,
        kind: CollectionKind,
        fallback: &'static str,
        work: impl Future<Output = Result<(), CollectionError>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Window, &mut Context<Self>) + 'static,
    ) {
        let job = cx.global::<Services>().runtime().spawn(work);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = job.await else {
                return;
            };
            let _ = this.update_in(cx, |_, window, cx| match result {
                Ok(()) => done(window, cx),
                Err(err) => {
                    Toasts::push(window, cx, Toast::error(error_text(&err, &kind, fallback)));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn create(
        &mut self,
        kind: CollectionKind,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.account_id.clone();
        let form_kind = kind.clone();
        let form = cx.new(|cx| CreateForm::new(account, form_kind, parent, window, cx));
        let sub = cx.subscribe_in(&form, window, |this, _, event: &CreateEvent, window, cx| {
            let CreateEvent::Created { id, .. } = event;
            let Some(creating) = this.creating.take() else {
                return;
            };
            let path = this
                .entries(creating.kind.clone(), cx)
                .into_iter()
                .find(|e| e.node.id == *id)
                .map(|e| e.path)
                .unwrap_or_default();
            let text = if is_label(&creating.kind) {
                m::settings_collections_label_created(path)
            } else {
                m::settings_collections_folder_created(path)
            };
            Toasts::push(window, cx, Toast::success(text));
            cx.notify();
        });
        self.creating = Some(Creating {
            kind,
            form,
            _sub: sub,
        });
        cx.notify();
    }

    fn on_dialog(&mut self, event: &DialogEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DialogEvent::Closed => {
                self.dialogs
                    .closed(|this: &mut Self| &mut this.dialogs, window, cx);
                cx.notify();
            }
            DialogEvent::Deleted { kind, name, .. } => {
                let text = if is_label(kind) {
                    m::mail_collection_label_deleted(name)
                } else {
                    m::mail_collection_folder_deleted(name)
                };
                Toasts::push(window, cx, Toast::success(text));
            }
        }
    }

    fn menu(
        &self,
        entry: &CollectionEntry,
        all: &[CollectionEntry],
        cx: &mut Context<Self>,
    ) -> Vec<MenuEntry> {
        let this = cx.entity().downgrade();
        let mut out = vec![MenuEntry::title(entry.path.clone())];
        out.push(favorite_item(&this, entry));
        out.extend(create_item(&this, (), entry));
        out.push(MenuEntry::Separator);
        let siblings = sibling_ids(all, &entry.node.id);
        out.extend(manage_items(&this, (), entry, &siblings));
        out
    }

    fn row(
        &self,
        entry: &CollectionEntry,
        all: &[CollectionEntry],
        ambiguous: &HashSet<String>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let node = &entry.node;
        let key = format!("settings-collection-{}", node.id);
        let tint = match (&node.kind, node.color.as_deref()) {
            (CollectionKind::Label, color) => collection_color(Some(color.unwrap_or("pine"))),
            (_, Some(color)) => collection_color(Some(color)),
            (_, None) => ColorToken::FgMuted,
        };
        let icon = match (&node.kind, node.sealed) {
            (_, true) => IconName::Secure,
            (CollectionKind::Label, _) => IconName::Label,
            _ => IconName::Folder,
        };
        let name = if node.sealed {
            m::mail_collection_locked_name().to_owned()
        } else {
            node.name.clone()
        };
        let show_path = !node.sealed
            && entry.depth > 0
            && ambiguous.contains(&thelemail_core::collections::rules::fold_name(&node.name));
        let indent = entry.depth.min(MAX_INDENT_DEPTH) as f32 * INDENT;
        let trailing: AnyElement = if node.sealed {
            div()
                .flex_none()
                .child(
                    Icon::labelled(
                        SharedString::from(format!("{key}-locked")),
                        IconName::Secure,
                        m::settings_collections_locked_row(),
                    )
                    .size(ICON)
                    .color(theme.color(ColorToken::FgFaint)),
                )
                .into_any_element()
        } else {
            let path = entry.path.clone();
            let trigger_key = key.clone();
            DropdownMenu::new(SharedString::from(format!("{key}-more")))
                .width(MENU_WIDTH)
                .placement(Placement::Bottom)
                .align(Align::End)
                .theme(theme)
                .entries(self.menu(entry, all, cx))
                .trigger(move |open, toggle, _| {
                    Button::new(SharedString::from(format!("{trigger_key}-more-btn")))
                        .ghost()
                        .size(Size::IconXs)
                        .icon(IconName::More)
                        .expanded(open)
                        .accessibility_label(m::mail_sidebar_actions(&path))
                        .theme(theme)
                        .on_click(move |_, window, cx| toggle(window, cx))
                })
                .into_any_element()
        };
        let line = div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .min_h(px(44.0))
            .px(px(16.0))
            .py(px(6.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderSoft))
            .child(div().flex_none().w(px(indent)))
            .child(
                Icon::hidden(icon)
                    .size(ICON)
                    .color(theme.color(if node.sealed {
                        ColorToken::FgFaint
                    } else {
                        tint
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .font_family(FONT_SANS.name)
                                    .text_size(px(13.5 * FONT_SANS.size_adjust))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.color(if node.sealed {
                                        ColorToken::FgMuted
                                    } else {
                                        ColorToken::FgStrong
                                    }))
                                    .child(Text::new(
                                        ElementId::Name(format!("{key}-name").into()),
                                        name.into(),
                                    )),
                            )
                            .when(node.favorite, |el| {
                                el.child(
                                    Icon::labelled(
                                        SharedString::from(format!("{key}-favorite")),
                                        IconName::StarredOn,
                                        m::mail_sidebar_favorites(),
                                    )
                                    .size(11.0)
                                    .color(theme.color(ColorToken::Warning500)),
                                )
                            }),
                    )
                    .when(show_path, |el| {
                        el.child(
                            div()
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .font_family(FONT_SANS.name)
                                .text_size(px(12.0 * FONT_SANS.size_adjust))
                                .text_color(theme.color(ColorToken::FgMuted))
                                .child(Text::new(
                                    ElementId::Name(format!("{key}-path").into()),
                                    entry.path.clone().into(),
                                )),
                        )
                    }),
            )
            .child(trailing);
        if node.sealed {
            return line.into_any_element();
        }
        ContextMenu::new(SharedString::from(format!("{key}-menu")), line)
            .width(MENU_WIDTH)
            .theme(theme)
            .entries(self.menu(entry, all, cx))
            .into_any_element()
    }

    fn card(
        &self,
        kind: CollectionKind,
        load: Load,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = is_label(&kind);
        let slug = kind_key(&kind);
        let mut card = SettingsCard::new(SharedString::from(format!("settings-{slug}-card")))
            .title(if label {
                m::mail_collection_labels()
            } else {
                m::mail_collection_folders()
            })
            .theme(theme);
        match load {
            Load::Pending => {
                return card
                    .child(
                        LoadState::loading(
                            SharedString::from(format!("settings-{slug}-loading")),
                            m::common_loading(),
                        )
                        .rows(3)
                        .theme(theme),
                    )
                    .into_any_element();
            }
            Load::Failed => {
                let this = cx.weak_entity();
                return card
                    .child(
                        LoadState::error(
                            SharedString::from(format!("settings-{slug}-failed")),
                            m::mail_sidebar_collections_failed(),
                        )
                        .on_retry(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| this.retry(cx));
                        })
                        .theme(theme),
                    )
                    .into_any_element();
            }
            Load::Ready => {}
        }
        let all = self.entries(kind.clone(), cx);
        let count = all.len() as u64;
        card = card.badge(
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(12.5 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    ElementId::Name(format!("settings-{slug}-count").into()),
                    if label {
                        m::settings_collections_label_count(count)
                    } else {
                        m::settings_collections_folder_count(count)
                    }
                    .into(),
                )),
        );
        if all.is_empty() {
            card = card.child(
                EmptyState::new(
                    SharedString::from(format!("settings-{slug}-empty")),
                    if label {
                        m::settings_collections_no_labels()
                    } else {
                        m::settings_collections_no_folders()
                    },
                )
                .icon(if label {
                    IconName::Label
                } else {
                    IconName::Folder
                })
                .compact()
                .theme(theme),
            );
        }
        let ambiguous = ambiguous_names(
            all.iter()
                .filter(|e| !e.node.sealed)
                .map(|e| e.node.name.as_str()),
        );
        for entry in &all {
            card = card.child(self.row(entry, &all, &ambiguous, theme, cx));
        }
        card = card.child(self.create_row(kind, theme, cx));
        card.into_any_element()
    }

    fn create_row(&self, kind: CollectionKind, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let slug = kind_key(&kind);
        let label = is_label(&kind);
        let this = cx.weak_entity();
        let row = div()
            .px(px(16.0))
            .py(px(12.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderSoft));
        match self.creating.as_ref().filter(|c| c.kind == kind) {
            Some(creating) => row
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(creating.form.clone())
                .child(
                    div().flex().child(
                        Button::new(SharedString::from(format!("settings-{slug}-create-cancel")))
                            .variant(Variant::Ghost)
                            .size(Size::Sm)
                            .label(m::common_cancel())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.creating = None;
                                    cx.notify();
                                });
                            }),
                    ),
                )
                .into_any_element(),
            None => row
                .child(
                    Button::new(SharedString::from(format!("settings-{slug}-create")))
                        .tonal()
                        .size(Size::Sm)
                        .icon(if label {
                            IconName::Add
                        } else {
                            IconName::FolderAdd
                        })
                        .label(if label {
                            m::mail_collection_new_label()
                        } else {
                            m::mail_collection_new_folder()
                        })
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let kind = kind.clone();
                            let _ = this.update(cx, |this, cx| this.create(kind, None, window, cx));
                        }),
                )
                .into_any_element(),
        }
    }
}

impl Manage for Collections {
    type Place = ();

    fn toggle_favorite(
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
            |_, _| {},
        );
    }

    fn begin_create(
        &mut self,
        _: (),
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.create(
            entry.node.kind.clone(),
            Some(entry.node.id.clone()),
            window,
            cx,
        );
    }

    fn show_dialog(
        &mut self,
        which: DialogKind,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let account = self.account_id.clone();
        let mut slot = std::mem::take(&mut self.dialogs);
        slot.open(which, account, entry.clone(), window, cx, Self::on_dialog);
        self.dialogs = slot;
    }

    fn set_color(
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
            |_, _| {},
        );
    }

    fn nudge(
        &mut self,
        _: (),
        entry: &CollectionEntry,
        delta: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = entry.node.kind.clone();
        let all = self.entries(kind.clone(), cx);
        let ids = sibling_ids(&all, &entry.node.id);
        let Some(at) = ids.iter().position(|id| *id == entry.node.id) else {
            return;
        };
        let to = at as i64 + delta;
        if to < 0 || to >= ids.len() as i64 {
            return;
        }
        let order = move_among_siblings(&ids, &entry.node.id, to);
        let core = cx.global::<Services>().core().clone();
        let account = self.account_id.clone();
        let parent = entry.node.parent_id.clone();
        let work_kind = kind.clone();
        self.act(
            kind,
            m::mail_collection_reorder_failed(),
            async move { ops::reorder(&core, &account, work_kind, parent, &order).await },
            window,
            cx,
            |_, _| {},
        );
    }
}

impl Render for Collections {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let load = self.load(cx);
        let sealed = load == Load::Ready
            && self
                .entries(CollectionKind::Folder, cx)
                .iter()
                .chain(self.entries(CollectionKind::Label, cx).iter())
                .any(|e| e.node.sealed);
        let mut cards = Vec::new();
        if sealed {
            cards.push(
                SettingsNote::new("settings-collections-locked", IconName::Secure)
                    .theme(theme)
                    .child(Text::new(
                        "settings-collections-locked-text".into(),
                        m::settings_collections_locked_note().into(),
                    ))
                    .into_any_element(),
            );
        }
        cards.push(self.card(CollectionKind::Folder, load, theme, cx));
        cards.push(self.card(CollectionKind::Label, load, theme, cx));
        div()
            .child(page(m::settings_collections_desc(), cards, theme))
            .children(self.dialogs.element())
    }
}
