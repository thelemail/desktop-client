use std::time::Duration;
use thelemail_ui::zoom::px;

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EntityId, IntoElement, ParentElement, Styled,
    Subscription, WeakEntity, Window, div,
};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::rules::MAX_CREATE_DEPTH;
use thelemail_core::collections::tree::CollectionEntry;
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::overlay::{MenuEntry, MenuItem};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use super::dialogs::{DeleteDialog, DialogEvent, EditDialog, MoveDialog};
use super::text::{COLORS, allows_none, color_name, shown_color};

const DOT: f32 = 10.0;
const DOT_GAP: f32 = 10.0;
const LINGER: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Edit,
    Move,
    Delete,
}

pub trait Manage: Sized + 'static {
    type Place: Copy + 'static;

    fn toggle_favorite(
        &mut self,
        entry: &CollectionEntry,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    fn begin_create(
        &mut self,
        place: Self::Place,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    fn show_dialog(
        &mut self,
        which: DialogKind,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    fn set_color(
        &mut self,
        entry: &CollectionEntry,
        color: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    );

    fn nudge(
        &mut self,
        place: Self::Place,
        entry: &CollectionEntry,
        delta: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    );
}

fn is_folder(kind: &CollectionKind) -> bool {
    *kind != CollectionKind::Label
}

fn swatch(key: Option<&'static str>, label: &'static str) -> impl Fn(bool, &Theme) -> AnyElement {
    move |_, theme| {
        let dot = div().size(px(DOT)).rounded_full().flex_none();
        let dot = match key {
            Some(key) => dot.bg(theme.color(collection_color(Some(key)))),
            None => dot
                .border_1()
                .border_color(theme.color(ColorToken::BorderStrong)),
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(DOT_GAP))
            .child(dot)
            .child(div().whitespace_nowrap().child(label))
            .into_any_element()
    }
}

fn shortcut(up: bool) -> &'static str {
    match (cfg!(target_os = "macos"), up) {
        (true, true) => "⌥⇧↑",
        (true, false) => "⌥⇧↓",
        (false, true) => "Alt+Shift+↑",
        (false, false) => "Alt+Shift+↓",
    }
}

pub fn favorite_item<T: Manage>(this: &WeakEntity<T>, entry: &CollectionEntry) -> MenuEntry {
    let favorite = entry.node.favorite;
    let target = entry.clone();
    let weak = this.clone();
    MenuItem::new(if favorite {
        m::mail_sidebar_remove_favorite()
    } else {
        m::mail_sidebar_add_favorite()
    })
    .icon(if favorite {
        IconName::StarSolid
    } else {
        IconName::Star
    })
    .on_select(move |window, cx| {
        weak.update(cx, |this, cx| {
            this.toggle_favorite(&target, !favorite, window, cx)
        })
        .ok();
    })
    .into()
}

pub fn create_item<T: Manage>(
    this: &WeakEntity<T>,
    place: T::Place,
    entry: &CollectionEntry,
) -> Option<MenuEntry> {
    if entry.depth >= MAX_CREATE_DEPTH {
        return None;
    }
    let folder = is_folder(&entry.node.kind);
    let target = entry.clone();
    let weak = this.clone();
    Some(
        MenuItem::new(if folder {
            m::mail_sidebar_new_subfolder()
        } else {
            m::mail_sidebar_new_sublabel()
        })
        .icon(if folder {
            IconName::FolderPlus
        } else {
            IconName::Plus
        })
        .on_select(move |window, cx| {
            weak.update(cx, |this, cx| this.begin_create(place, &target, window, cx))
                .ok();
        })
        .into(),
    )
}

fn dialog_item<T: Manage>(
    this: &WeakEntity<T>,
    which: DialogKind,
    entry: &CollectionEntry,
    item: MenuItem,
) -> MenuEntry {
    let target = entry.clone();
    let weak = this.clone();
    item.on_select(move |window, cx| {
        weak.update(cx, |this, cx| this.show_dialog(which, &target, window, cx))
            .ok();
    })
    .into()
}

pub fn manage_items<T: Manage>(
    this: &WeakEntity<T>,
    place: T::Place,
    entry: &CollectionEntry,
    siblings: &[String],
) -> Vec<MenuEntry> {
    let kind = entry.node.kind.clone();
    let folder = is_folder(&kind);
    let mut out = vec![dialog_item(
        this,
        DialogKind::Edit,
        entry,
        MenuItem::new(m::mail_collection_rename()).icon(IconName::Pencil),
    )];

    let current = shown_color(&kind, entry.node.color.as_deref());
    let none = allows_none(&kind).then_some(None);
    let colors: Vec<MenuEntry> = none
        .into_iter()
        .chain(COLORS.iter().map(|k| Some(*k)))
        .map(|key: Option<&'static str>| {
            let target = entry.clone();
            let weak = this.clone();
            let on = current.as_deref() == key;
            let label = key.map_or(m::mail_collection_no_color(), color_name);
            MenuItem::new(label)
                .radio(on)
                .body(swatch(key, label))
                .keep_open()
                .on_select(move |window, cx| {
                    if on {
                        return;
                    }
                    weak.update(cx, |this, cx| {
                        this.set_color(&target, key.map(str::to_owned), window, cx)
                    })
                    .ok();
                })
                .into()
        })
        .collect();
    out.push(
        MenuItem::new(m::mail_collection_color())
            .icon(IconName::Palette)
            .submenu(colors)
            .into(),
    );
    out.push(dialog_item(
        this,
        DialogKind::Move,
        entry,
        MenuItem::new(m::mail_collection_move_to()).icon(IconName::FolderArrowDown),
    ));

    if siblings.len() > 1 {
        let at = siblings.iter().position(|id| *id == entry.node.id);
        for (delta, label, icon, edge) in [
            (-1, m::mail_sidebar_move_up(), IconName::ArrowUp, Some(0)),
            (
                1,
                m::mail_sidebar_move_down(),
                IconName::ArrowDown,
                Some(siblings.len() - 1),
            ),
        ] {
            let target = entry.clone();
            let weak = this.clone();
            out.push(
                MenuItem::new(label)
                    .icon(icon)
                    .shortcut(shortcut(delta < 0))
                    .disabled(at == edge)
                    .on_select(move |window, cx| {
                        weak.update(cx, |this, cx| this.nudge(place, &target, delta, window, cx))
                            .ok();
                    })
                    .into(),
            );
        }
    }

    out.push(MenuEntry::Separator);
    out.push(dialog_item(
        this,
        DialogKind::Delete,
        entry,
        MenuItem::new(if folder {
            m::mail_collection_delete_folder_item()
        } else {
            m::mail_collection_delete_label_item()
        })
        .icon(IconName::TrashCan)
        .danger(),
    ));
    out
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

    fn id(&self) -> EntityId {
        match self {
            Self::Edit(view) => view.entity_id(),
            Self::Move(view) => view.entity_id(),
            Self::Delete(view) => view.entity_id(),
        }
    }
}

#[derive(Default)]
pub struct DialogSlot {
    dialog: Option<Dialog>,
    subs: Vec<Subscription>,
}

pub type OnDialog<T> = fn(&mut T, &DialogEvent, &mut Window, &mut Context<T>);

impl DialogSlot {
    pub fn open<T: 'static>(
        &mut self,
        which: DialogKind,
        account_id: String,
        entry: CollectionEntry,
        window: &mut Window,
        cx: &mut Context<T>,
        on_event: OnDialog<T>,
    ) {
        let dialog = match which {
            DialogKind::Edit => {
                let view = cx.new(|cx| EditDialog::new(account_id, entry, window, cx));
                self.subs =
                    vec![
                        cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                            on_event(this, event, window, cx)
                        }),
                    ];
                Dialog::Edit(view)
            }
            DialogKind::Move => {
                let view = cx.new(|cx| MoveDialog::new(account_id, entry, window, cx));
                self.subs =
                    vec![
                        cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                            on_event(this, event, window, cx)
                        }),
                    ];
                Dialog::Move(view)
            }
            DialogKind::Delete => {
                let view = cx.new(|cx| DeleteDialog::new(account_id, entry, window, cx));
                self.subs =
                    vec![
                        cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                            on_event(this, event, window, cx)
                        }),
                    ];
                Dialog::Delete(view)
            }
        };
        self.dialog = Some(dialog);
        cx.notify();
    }

    pub fn element(&self) -> Option<AnyElement> {
        self.dialog.as_ref().map(Dialog::element)
    }

    pub fn closed<T: 'static>(
        &self,
        slot: fn(&mut T) -> &mut DialogSlot,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        let Some(id) = self.dialog.as_ref().map(Dialog::id) else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(LINGER).await;
            let _ = this.update(cx, |this, cx| {
                let slot = slot(this);
                if slot.dialog.as_ref().map(Dialog::id) == Some(id) {
                    slot.dialog = None;
                    slot.subs.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
