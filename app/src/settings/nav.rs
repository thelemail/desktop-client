use gpui_kit::base::Link as LinkRoot;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement as _, Styled, Text, Window, div, relative,
};
use thelemail_i18n::m;
use thelemail_ui::avatar::{palette_slot, sender};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::icons::{IconName, Morph, MorphIcon};
use thelemail_ui::nav_row::NavRow;
use thelemail_ui::scroll_area::ScrollArea;
use thelemail_ui::theme::{Appearance, Theme, ThemeChoice};
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::Settings;
use super::data::{Group, Item, groups, label, nav_section};
use crate::router::SettingsSection;
use crate::services::Services;

pub(super) const WIDTH: f32 = 248.0;
const PAD_X: f32 = 14.0;
const LABEL_PAD_X: f32 = 10.0;
const DRAG_STRIP: f32 = 38.0;
const TITLE_FONT: f32 = 23.0;
const TITLE_WEIGHT: f32 = 665.0;
const GROUP_FONT: f32 = 12.5;
const GROUP_WEIGHT: f32 = 570.0;
const GROUP_GAP: f32 = 17.0;
const THEME_ICON: f32 = 17.0;
const AVATAR: f32 = 32.0;

fn theme_toggle(theme: Theme) -> Button {
    let dark = theme.appearance == Appearance::Dark;
    let (hint, next) = if dark {
        (m::settings_theme_to_light(), ThemeChoice::Light)
    } else {
        (m::settings_theme_to_dark(), ThemeChoice::Dark)
    };
    Button::new("settings-theme")
        .variant(Variant::Ghost)
        .size(Size::IconSm)
        .content(
            MorphIcon::new("settings-theme-icon", Morph::Theme)
                .active(!dark)
                .size(THEME_ICON)
                .color(ColorToken::FgMuted),
        )
        .tooltip(hint)
        .accessibility_label(hint)
        .theme(theme)
        .on_click(move |_, _, cx| crate::appearance::set(next, cx))
}

impl Settings {
    fn nav_row(&self, item: Item, theme: Theme, cx: &mut Context<Self>) -> NavRow {
        let open = self.opener(item.section.clone(), cx);
        NavRow::new(
            SharedString::from(format!("settings-nav-{:?}", item.section)),
            item.icon,
            label(&item.section),
        )
        .active(item.section == nav_section(&self.section))
        .theme(theme)
        .on_click(move |_, _, cx| open(cx))
    }

    fn back_button(&self, narrow: bool, theme: Theme, cx: &mut Context<Self>) -> Button {
        let this = cx.weak_entity();
        Button::new("settings-back")
            .variant(Variant::Ghost)
            .size(Size::Sm)
            .icon(IconName::Back)
            .accessibility_label(m::settings_nav_back_to_inbox())
            .when(!narrow, |b| b.label(m::settings_nav_back_to_inbox()))
            .theme(theme)
            .on_click(move |_, _, cx| {
                let _ = this.update(cx, |this, cx| this.back_to_mail(cx));
            })
    }

    fn account_link(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let me = cx
            .global::<Services>()
            .core()
            .account()
            .profile(&self.account_id)
            .data()
            .cloned();
        let email = self.email(cx);
        let name = me
            .as_ref()
            .map(|me| me.full_name.trim().to_owned())
            .unwrap_or_default();
        let mut who = sender(&name, &email, None);
        who.slot = palette_slot(&self.account_id);
        let avatar = crate::avatars::own_avatar(
            cx,
            "settings-nav-avatar",
            &self.account_id,
            me.as_ref().and_then(|me| me.avatar_path.as_deref()),
            &who,
        )
        .size(AVATAR)
        .tones(ColorToken::Pine100, ColorToken::Pine700)
        .theme(theme);
        let named = !name.is_empty();
        let shown = SharedString::from(if named { name } else { email.clone() });
        let line = |size: f32, color: ColorToken| {
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .font_family(FONT_SANS.name)
                .text_size(px(size * FONT_SANS.size_adjust))
                .line_height(relative(1.3))
                .text_color(theme.color(color))
        };
        let focus = window
            .use_keyed_state("settings-nav-account-focus", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ring = focus.is_focused(window) && window.last_input_was_keyboard();
        let open = self.opener(SettingsSection::Profile, cx);
        div()
            .flex_none()
            .pt(px(8.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::BorderRow))
            .child(
                LinkRoot::new("settings-nav-account")
                    .track_focus(&focus)
                    .accessibility_label(shown.clone())
                    .on_activate(move |_, _, cx| open(cx))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .when(ring, |el| {
                        el.face(
                            Face::new(theme.color(ColorToken::BgRaised))
                                .edge_width(theme.color(ColorToken::FocusRing), theme.ring()),
                        )
                    })
                    .child(avatar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                line(13.5, ColorToken::FgStrong)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(shown),
                            )
                            .when(named, |el| {
                                el.child(line(12.0, ColorToken::FgMuted).child(email))
                            }),
                    )
                    .child(
                        MorphIcon::new("settings-nav-account-icon", Morph::Person)
                            .active(nav_section(&self.section) == SettingsSection::Profile)
                            .size(14.0)
                            .color(ColorToken::FgMuted),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn nav(
        &self,
        narrow: bool,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if narrow {
            self.nav_strip(theme, window, cx)
        } else {
            self.nav_column(theme, window, cx)
        }
    }

    fn nav_strip(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back = self.back_button(true, theme, cx);
        let items: Vec<_> = groups()
            .into_iter()
            .enumerate()
            .map(|(i, group)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .px(px(6.0))
                    .when(i > 0, |el| {
                        el.border_l_1()
                            .border_color(theme.color(ColorToken::BorderSoft))
                    })
                    .children(
                        group
                            .items
                            .into_iter()
                            .map(|item| self.nav_row(item, theme, cx)),
                    )
            })
            .collect();
        crate::chrome::drag("settings-nav-strip-bar", window, cx)
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .pl(px(10.0 + crate::chrome::leading()))
            .py(px(6.0))
            .when(crate::chrome::WINDOWS, |el| el.pr(px(0.0)).py(px(0.0)))
            .border_b_1()
            .border_color(theme.color(ColorToken::BorderRow))
            .bg(theme.color(ColorToken::BgRaised))
            .child(div().flex_none().occlude().child(back))
            .child(
                div().flex_1().min_w_0().occlude().child(
                    ScrollArea::horizontal("settings-nav-strip")
                        .flex_1()
                        .min_w_0()
                        .content(|c| c.flex().items_center())
                        .theme(theme)
                        .children(items),
                ),
            )
            .children(crate::chrome::controls(window, theme))
            .into_any_element()
    }

    fn nav_group(&self, group: Group, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id(SharedString::from(group.id.element_id()))
            .flex()
            .flex_col()
            .gap(px(1.0))
            .child(
                div()
                    .px(px(LABEL_PAD_X))
                    .pb(px(4.0))
                    .font_family(FONT_SANS.name)
                    .text_size(px(GROUP_FONT * FONT_SANS.size_adjust))
                    .font_weight(FontWeight(GROUP_WEIGHT))
                    .line_height(relative(1.4))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(Text::new("label".into(), group.id.label().into())),
            )
            .children(
                group
                    .items
                    .into_iter()
                    .map(|item| self.nav_row(item, theme, cx)),
            )
            .into_any_element()
    }

    fn nav_column(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let back = self.back_button(false, theme, cx);
        let sections: Vec<_> = groups()
            .into_iter()
            .map(|group| self.nav_group(group, theme, cx))
            .collect();
        let account = self.account_link(theme, window, cx);
        div()
            .id("settings-nav")
            .role(Role::Navigation)
            .aria_label(m::settings_nav_aria())
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .px(px(PAD_X))
            .pb(px(8.0))
            .bg(theme.color(ColorToken::BgRaised))
            .border_r_1()
            .border_color(theme.color(ColorToken::BorderRow))
            .map(|el| {
                if crate::chrome::MACOS {
                    el.child(
                        crate::chrome::drag("settings-nav-top", window, cx)
                            .flex_none()
                            .h(px(DRAG_STRIP))
                            .mx(px(-PAD_X)),
                    )
                } else {
                    el.pt(px(16.0))
                }
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .ml(px(-4.0))
                    .mb(px(13.0))
                    .child(back)
                    .child(theme_toggle(theme)),
            )
            .child(
                div()
                    .flex_none()
                    .mb(px(GROUP_GAP))
                    .px(px(LABEL_PAD_X))
                    .font_family(FONT_SANS.name)
                    .text_size(px(TITLE_FONT * FONT_SANS.size_adjust))
                    .font_weight(FontWeight(TITLE_WEIGHT))
                    .line_height(relative(1.15))
                    .text_color(theme.color(ColorToken::FgStrong))
                    .child(m::settings_nav_fallback()),
            )
            .child(
                ScrollArea::vertical("settings-nav-groups")
                    .flex_1()
                    .min_h_0()
                    .content(|c| c.flex().flex_col().gap(px(GROUP_GAP)).pb(px(18.0)))
                    .theme(theme)
                    .children(sections),
            )
            .child(account)
            .into_any_element()
    }
}
