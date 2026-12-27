use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{
    App, Global, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, Window, actions,
};
use thelemail_i18n::m;
use thelemail_ui::theme::{Theme, ThemeChoice};

use crate::mail::compose::{CloseCompose, SendMessage};
use crate::mail::reader::{CloseFind, FindInMessage, FindNext, FindPrevious, PrintMessage};
use crate::mail::{
    Archive, Forward as ForwardMessage, NewMessage, OpenLabelPicker, OpenMovePicker, Reply,
    ReplyAll, ToggleRead, ToggleSidebar, ToggleStar,
};
use crate::nav::navigator;
use crate::router::{AccountPage, AuthPage, Route, SettingsSection};
#[cfg(debug_assertions)]
use crate::router::{DebugPage, GalleryTab};
use crate::settings::search::FindSetting;
use crate::window::show_main;

#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($key:literal) => {
        concat!("cmd-", $key)
    };
}

#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($key:literal) => {
        concat!("ctrl-", $key)
    };
}

const HELP_URL: &str = "https://thelemail.com/documentation";

actions!(
    thelemail,
    [
        About,
        Settings,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        Back,
        Forward,
        ToggleFullScreen,
        Minimize,
        Zoom,
        ShowMain,
        OpenEmailLink,
        Help,
        CloseWindow,
        ThemeLight,
        ThemeDark,
        ThemeSystem,
        TokenGallery,
        ActualSize,
        ZoomIn,
        ZoomOut
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageState {
    pub starred: bool,
    pub unread: bool,
}

impl Default for MessageState {
    fn default() -> Self {
        Self {
            starred: false,
            unread: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MenuState {
    message: MessageState,
    sidebar: bool,
}

impl Default for MenuState {
    fn default() -> Self {
        Self {
            message: MessageState::default(),
            sidebar: true,
        }
    }
}

impl Global for MenuState {}

pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
    cx.on_action(|_: &About, cx| open_settings(SettingsSection::About, cx));
    cx.on_action(|_: &Settings, cx| open_settings(SettingsSection::Account, cx));
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| crate::leave::quit(cx));
    cx.on_action(|_: &Back, cx| navigator(cx).update(cx, |nav, cx| nav.back(cx)));
    cx.on_action(|_: &Forward, cx| navigator(cx).update(cx, |nav, cx| nav.forward(cx)));
    cx.on_action(|_: &ToggleFullScreen, cx| {
        with_active_window(cx, |window| window.toggle_fullscreen())
    });
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |window| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |window| window.zoom_window()));
    cx.on_action(|_: &ShowMain, cx| show_main(cx));
    cx.on_action(|_: &OpenEmailLink, cx| {
        show_main(cx);
        crate::gate::open_link(Route::Auth(AuthPage::OpenLink), cx);
    });
    cx.on_action(|_: &Help, cx| cx.open_url(HELP_URL));
    cx.on_action(|_: &CloseWindow, cx| crate::window::close_active(cx));
    cx.on_action(|_: &ActualSize, cx| crate::zoom::set(thelemail_ui::zoom::ACTUAL, cx));
    cx.on_action(|_: &ZoomIn, cx| crate::zoom::step(true, cx));
    cx.on_action(|_: &ZoomOut, cx| crate::zoom::step(false, cx));
    cx.on_action(|_: &ThemeLight, cx| crate::appearance::set(ThemeChoice::Light, cx));
    cx.on_action(|_: &ThemeDark, cx| crate::appearance::set(ThemeChoice::Dark, cx));
    cx.on_action(|_: &ThemeSystem, cx| crate::appearance::set(ThemeChoice::System, cx));
    #[cfg(debug_assertions)]
    cx.on_action(|_: &TokenGallery, cx| {
        show_main(cx);
        navigator(cx).update(cx, |nav, cx| {
            nav.push(Route::Debug(DebugPage::Tokens(GalleryTab::Colours)), cx)
        });
    });
    refresh(cx);
}

pub fn refresh(cx: &mut App) {
    let state = state(cx);
    let theme = cx.try_global::<Theme>().map(|t| t.choice);
    cx.set_menus(menus(state, theme));
}

pub fn sync_message(message: MessageState, cx: &mut App) {
    update(cx, |state| state.message = message);
}

pub fn sync_sidebar(shown: bool, cx: &mut App) {
    update(cx, |state| state.sidebar = shown);
}

fn state(cx: &App) -> MenuState {
    cx.try_global::<MenuState>().copied().unwrap_or_default()
}

fn update(cx: &mut App, change: impl FnOnce(&mut MenuState)) {
    let mut next = state(cx);
    change(&mut next);
    if cx.try_global::<MenuState>() == Some(&next) {
        return;
    }
    cx.set_global(next);
    cx.defer(refresh);
}

fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new(secondary!(","), Settings, None),
        KeyBinding::new(secondary!("q"), Quit, None),
        KeyBinding::new(secondary!("["), Back, None),
        KeyBinding::new(secondary!("]"), Forward, None),
        KeyBinding::new(secondary!("m"), Minimize, None),
        KeyBinding::new(secondary!("w"), CloseWindow, None),
        KeyBinding::new(secondary!("k"), FindSetting, Some("Settings")),
        KeyBinding::new(secondary!("n"), NewMessage, Some("MailApp")),
        KeyBinding::new(secondary!("f"), FindInMessage, Some("MailApp")),
        KeyBinding::new(secondary!("g"), FindNext, Some("MailApp")),
        KeyBinding::new(secondary!("shift-g"), FindPrevious, Some("MailApp")),
        KeyBinding::new("escape", CloseFind, Some("BodyFind")),
        KeyBinding::new("escape", CloseFind, Some("BodyFind > Input")),
        KeyBinding::new(secondary!("p"), PrintMessage, Some("MailApp")),
        KeyBinding::new(secondary!("enter"), SendMessage, Some("Compose")),
        KeyBinding::new("escape", CloseCompose, Some("Compose")),
        KeyBinding::new(secondary!("c"), Copy, Some("MailReader")),
        KeyBinding::new("v", OpenMovePicker, Some("MailMenuHint")),
        KeyBinding::new("l", OpenLabelPicker, Some("MailMenuHint")),
        KeyBinding::new(secondary!("0"), ActualSize, None),
        KeyBinding::new(secondary!("="), ZoomIn, None),
        KeyBinding::new(secondary!("+"), ZoomIn, None),
        KeyBinding::new(secondary!("-"), ZoomOut, None),
        KeyBinding::new(secondary!("r"), Reply, Some("MailApp")),
        KeyBinding::new(secondary!("shift-r"), ReplyAll, Some("MailApp")),
        KeyBinding::new(secondary!("shift-f"), ForwardMessage, Some("MailApp")),
        KeyBinding::new(secondary!("shift-u"), ToggleRead, Some("MailApp")),
        KeyBinding::new(secondary!("shift-l"), ToggleStar, Some("MailApp")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-a", Archive, Some("MailApp")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-e", Archive, Some("MailApp")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-s", ToggleSidebar, Some("MailApp")),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-s", ToggleSidebar, Some("MailApp")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-h", Hide, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("f11", ToggleFullScreen, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-left", Back, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("alt-right", Forward, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("f1", Help, None),
    ]
}

fn menus(state: MenuState, theme: Option<ThemeChoice>) -> Vec<Menu> {
    vec![
        Menu::new("Thelemail").items([
            MenuItem::action(m::desktop_menu_about(), About),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_settings(), Settings),
            MenuItem::separator(),
            MenuItem::os_submenu(m::desktop_menu_services(), SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_hide(), Hide),
            MenuItem::action(m::desktop_menu_hide_others(), HideOthers),
            MenuItem::action(m::desktop_menu_show_all(), ShowAll),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_quit(), Quit),
        ]),
        Menu::new(m::desktop_menu_file()).items([
            MenuItem::action(m::desktop_menu_new_message(), NewMessage),
            MenuItem::action(m::desktop_menu_close(), CloseWindow),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_open_link(), OpenEmailLink),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_print(), PrintMessage),
        ]),
        Menu::new(m::desktop_menu_edit()).items([
            MenuItem::os_action(m::desktop_menu_undo(), Undo, OsAction::Undo),
            MenuItem::os_action(m::desktop_menu_redo(), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(m::desktop_menu_cut(), Cut, OsAction::Cut),
            MenuItem::os_action(m::desktop_menu_copy(), Copy, OsAction::Copy),
            MenuItem::os_action(m::desktop_menu_paste(), Paste, OsAction::Paste),
            MenuItem::os_action(m::desktop_menu_select_all(), SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action(m::desktop_menu_find(), FindInMessage),
            MenuItem::action(m::desktop_menu_find_next(), FindNext),
            MenuItem::action(m::desktop_menu_find_previous(), FindPrevious),
        ]),
        Menu::new(m::desktop_menu_view()).items(view_items(state, theme)),
        Menu::new(m::desktop_menu_message()).items(message_items(state.message)),
        Menu::new(m::desktop_menu_window()).items([
            MenuItem::action(m::desktop_menu_minimize(), Minimize),
            MenuItem::action(m::desktop_menu_zoom(), Zoom),
            MenuItem::separator(),
            MenuItem::action("Thelemail", ShowMain),
        ]),
        Menu::new(m::desktop_menu_help())
            .items([MenuItem::action(m::desktop_menu_help_app(), Help)]),
    ]
}

fn view_items(state: MenuState, theme: Option<ThemeChoice>) -> Vec<MenuItem> {
    let sidebar = if state.sidebar {
        m::desktop_menu_hide_sidebar()
    } else {
        m::desktop_menu_show_sidebar()
    };
    let mut items = vec![
        MenuItem::action(m::desktop_menu_back(), Back),
        MenuItem::action(m::desktop_menu_forward(), Forward),
        MenuItem::separator(),
        MenuItem::action(m::settings_theme_light(), ThemeLight)
            .checked(theme == Some(ThemeChoice::Light)),
        MenuItem::action(m::settings_theme_dark(), ThemeDark)
            .checked(theme == Some(ThemeChoice::Dark)),
        MenuItem::action(m::settings_theme_system(), ThemeSystem)
            .checked(theme == Some(ThemeChoice::System)),
        MenuItem::separator(),
        MenuItem::action(m::desktop_menu_actual_size(), ActualSize),
        MenuItem::action(m::desktop_menu_zoom_in(), ZoomIn),
        MenuItem::action(m::desktop_menu_zoom_out(), ZoomOut),
        MenuItem::separator(),
        MenuItem::action(sidebar, ToggleSidebar),
    ];
    if cfg!(not(target_os = "macos")) {
        items.push(MenuItem::separator());
        items.push(MenuItem::action(
            m::desktop_menu_full_screen(),
            ToggleFullScreen,
        ));
    }
    if cfg!(debug_assertions) {
        items.push(MenuItem::separator());
        items.push(MenuItem::action("Token Gallery", TokenGallery));
    }
    items
}

fn message_items(message: MessageState) -> Vec<MenuItem> {
    let star = if message.starred {
        m::desktop_menu_unstar()
    } else {
        m::desktop_menu_star()
    };
    let read = if message.unread {
        m::desktop_menu_mark_read()
    } else {
        m::desktop_menu_mark_unread()
    };
    vec![
        MenuItem::action(m::desktop_menu_reply(), Reply),
        MenuItem::action(m::desktop_menu_reply_all(), ReplyAll),
        MenuItem::action(m::desktop_menu_forward_message(), ForwardMessage),
        MenuItem::separator(),
        MenuItem::action(m::desktop_menu_archive(), Archive),
        MenuItem::action(m::desktop_menu_move(), OpenMovePicker),
        MenuItem::action(m::desktop_menu_label(), OpenLabelPicker),
        MenuItem::separator(),
        MenuItem::action(star, ToggleStar),
        MenuItem::action(read, ToggleRead),
        MenuItem::separator(),
        MenuItem::action(m::desktop_menu_print(), PrintMessage),
    ]
}

fn open_settings(section: SettingsSection, cx: &mut App) {
    show_main(cx);
    navigator(cx).update(cx, |nav, cx| {
        nav.open_account_page(AccountPage::Settings(section), cx)
    });
}

fn with_active_window(cx: &mut App, f: impl FnOnce(&mut Window) + 'static) {
    if let Some(handle) = cx.active_window() {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| f(window));
        });
    }
}
