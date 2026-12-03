use gpui_kit::{Context, IntoElement, ParentElement, Styled, div, px};
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::rules::MAX_CREATE_DEPTH;
use thelemail_core::collections::tree::sibling_ids;
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::mail_chip::collection_color;
use thelemail_ui::overlay::{MenuEntry, MenuItem};
use thelemail_ui::tokens::ColorToken;

use super::actions::DialogKind;
use super::text::{COLORS, allows_none, color_name, shown_color};
use super::{CollectionsPane, Model, Row, Sec};
use crate::router::{AccountPage, Route, SettingsSection};

const DOT: f32 = 10.0;
const DOT_GAP: f32 = 10.0;

fn swatch(
    key: Option<&'static str>,
    label: &'static str,
) -> impl Fn(bool, &thelemail_ui::theme::Theme) -> gpui_kit::AnyElement {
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

        let favorite = entry.node.favorite;
        let target = entry.clone();
        let weak = this.clone();
        out.push(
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
                    this.set_favorite(&target, !favorite, window, cx)
                })
                .ok();
            })
            .into(),
        );

        if entry.depth < MAX_CREATE_DEPTH {
            let target = entry.clone();
            let weak = this.clone();
            out.push(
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
                    weak.update(cx, |this, cx| this.start_create(sec, &target, window, cx))
                        .ok();
                })
                .into(),
            );
        }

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
        let target = entry.clone();
        let weak = this.clone();
        out.push(
            MenuItem::new(m::mail_collection_rename())
                .icon(IconName::Pencil)
                .on_select(move |window, cx| {
                    weak.update(cx, |this, cx| {
                        this.open_dialog(DialogKind::Edit, &target, window, cx)
                    })
                    .ok();
                })
                .into(),
        );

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
                            this.recolor(&target, key.map(str::to_owned), window, cx)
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

        let target = entry.clone();
        let weak = this.clone();
        out.push(
            MenuItem::new(m::mail_collection_move_to())
                .icon(IconName::FolderArrowDown)
                .on_select(move |window, cx| {
                    weak.update(cx, |this, cx| {
                        this.open_dialog(DialogKind::Move, &target, window, cx)
                    })
                    .ok();
                })
                .into(),
        );

        let siblings = sibling_ids(model.full(&kind), &entry.node.id);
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
                            weak.update(cx, |this, cx| this.shift(sec, &target, delta, window, cx))
                                .ok();
                        })
                        .into(),
                );
            }
        }

        out.push(MenuEntry::Separator);
        let target = entry.clone();
        let weak = this.clone();
        out.push(
            MenuItem::new(if folder {
                m::mail_collection_delete_folder_item()
            } else {
                m::mail_collection_delete_label_item()
            })
            .icon(IconName::TrashCan)
            .danger()
            .on_select(move |window, cx| {
                weak.update(cx, |this, cx| {
                    this.open_dialog(DialogKind::Delete, &target, window, cx)
                })
                .ok();
            })
            .into(),
        );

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
