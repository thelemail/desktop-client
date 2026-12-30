mod account_head;
mod appearance;
mod auth_shell;
pub mod bridge;
mod chooser;
mod chrome;
mod confirm;
mod display;
#[cfg(debug_assertions)]
mod gallery;
mod gate;
#[cfg(debug_assertions)]
mod icon_gallery;
mod instance;
mod invite;
mod kit_flow;
mod language;
#[cfg(debug_assertions)]
mod language_gallery;
mod leave;
mod lifecycle;
mod logging;
mod login;
mod mail;
mod menus;
mod mirror_scope;
#[cfg(debug_assertions)]
mod motion_gallery;
pub mod nav;
mod offline_scope;
mod open_kit;
mod open_link;
mod phrase_input;
mod reauth;
mod recover;
mod recovery_page;
mod register;
pub mod router;
mod screens;
mod secure;
pub mod services;
mod settings;
mod shell;
mod slot;
mod spell;
mod switcher;
mod tray;
#[cfg(target_os = "macos")]
mod universal_links;
mod updater;
mod webauthn;
mod webview_import;
pub mod window;
mod zoom;

pub use boot::run;

#[cfg(debug_assertions)]
mod avatar_gallery;
mod avatars;
mod billing;
mod boot;
#[cfg(debug_assertions)]
mod brand_gallery;
#[cfg(debug_assertions)]
mod button_gallery;
#[cfg(debug_assertions)]
mod choice_gallery;
mod clipboard_html;
#[cfg(debug_assertions)]
mod editor_gallery;
#[cfg(debug_assertions)]
mod field_gallery;
#[cfg(debug_assertions)]
mod overlay_gallery;
#[cfg(debug_assertions)]
mod send_gallery;
#[cfg(debug_assertions)]
mod states_gallery;
#[cfg(debug_assertions)]
mod trust_gallery;
