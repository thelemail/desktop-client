use gpui_kit::{Context, Window};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::tree::{CollectionEntry, sibling_ids};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{MenuEntry, MenuItem};

use super::manage::{DialogKind, Manage, create_item, favorite_item, manage_items};
use super::{CollectionsPane, Model, Row, Sec};
use crate::router::{AccountPage, Route, SettingsSection};

impl Manage for CollectionsPane {
    type Place = Sec;

    fn toggle_favorite(
        &mut self,
        entry: &CollectionEntry,
        favorite: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_favorite(entry, favorite, window, cx);
    }

    fn begin_create(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_create(sec, entry, window, cx);
    }

    fn show_dialog(
        &mut self,
        which: DialogKind,
        entry: &CollectionEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_dialog(which, entry, window, cx);
    }

    fn set_color(
        &mut self,
        entry: &CollectionEntry,
        color: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.recolor(entry, color, window, cx);
    }

    fn nudge(
        &mut self,
        sec: Sec,
        entry: &CollectionEntry,
        delta: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shift(sec, entry, delta, window, cx);
    }
}

impl CollectionsPane {
    pub(super) fn menu_entries(
        &self,
        sec: Sec,
        row: &Row,
        model: &Model,
        cx: &mut Context<Self>,
    ) -> Vec<MenuEntry> {
        let entry = row.entry.clone();
        let kind = entry.node.kind.clone();
        let folder = kind != CollectionKind::Label;
        let has_kids = model.parents.contains(&entry.node.id);
        let this = cx.entity().downgrade();
        let mut out = vec![MenuEntry::title(entry.path.clone())];

        if has_kids {
            let open = entry.clone();
            let weak = this.clone();
            out.push(
                MenuItem::new(if folder {
                    m::mail_view_only_folder()
                } else {
                    m::mail_view_only_label()
                })
                .icon(IconName::FolderArrowDown)
                .on_select(move |_, cx| {
                    weak.update(cx, |this, cx| this.open(&open, true, cx)).ok();
                })
                .into(),
            );
        }

        out.push(favorite_item(&this, &entry));
        out.extend(create_item(&this, sec, &entry));

        if has_kids {
            let ids = self.subtree_parents(&entry.node.id, model, cx);
            for (open, label, icon) in [
                (true, m::mail_sidebar_expand_all(), IconName::ListTree),
                (
                    false,
                    m::mail_sidebar_collapse_all(),
                    IconName::ListDropdown,
                ),
            ] {
                let ids = ids.clone();
                let weak = this.clone();
                out.push(
                    MenuItem::new(label)
                        .icon(icon)
                        .on_select(move |_, cx| {
                            weak.update(cx, |this, cx| this.set_expanded(&ids, open, cx))
                                .ok();
                        })
                        .into(),
                );
            }
        }

        out.push(MenuEntry::Separator);
        let siblings = sibling_ids(model.full(&kind), &entry.node.id);
        out.extend(manage_items(&this, sec, &entry, &siblings));

        out.push(MenuEntry::Separator);
        let slot = self.slot;
        let shell = self.shell.clone();
        out.push(
            MenuItem::new(m::mail_collection_manage())
                .icon(IconName::Sliders)
                .on_select(move |_, cx| {
                    shell
                        .update(cx, |shell, cx| {
                            shell.open_route(
                                Route::Account {
                                    slot,
                                    page: AccountPage::Settings(SettingsSection::Collections),
                                },
                                cx,
                            )
                        })
                        .ok();
                })
                .into(),
        );
        out
    }
}
