pub(crate) mod anchor;
mod announce;
mod confirm;
mod dialog;
mod drawer;
mod focus;
pub mod layer;
mod lightbox;
mod link;
mod menu;
mod outside;
mod popover;
mod popover_item;
mod toast;
mod tooltip;
mod transition;

use gpui_kit::{App, KeyBinding, actions};

pub use anchor::{Place, anchored_passive, bounds_of};
pub use announce::{
    ANNOUNCE_CLEAR, ANNOUNCE_DELAY, Announcer, Politeness, announce, announce_assertive,
    announce_with,
};
pub use confirm::{ConfirmDialog, ConfirmTone};
pub use dialog::{
    Dialog, DialogField, DialogSize, NARROW, PARAGRAPH_GAP, Presentation, Sheet, Tone, prose,
};
pub use drawer::Drawer;
pub use gpui_kit::base::{Align, Placement};
pub use layer::{Layer, Z_TRANSITION, covered, native_surface, overlay_cover};
pub use lightbox::Lightbox;
pub use link::{LinkDialog, LinkDialogEvent};
pub use menu::{Check, ContextMenu, DropdownMenu, MenuEntry, MenuItem};
pub use outside::press_outside;
pub use popover::Popover;
pub use popover_item::PopoverItem;
pub use toast::{
    TOAST_DEFAULT, TOAST_ERROR, TOAST_VISIBLE, TOAST_WITH_ACTION, Toast, ToastId, ToastTone,
    Toasts, duration_for,
};
pub(crate) use tooltip::attach as tooltip_attach;
pub use tooltip::{TOOLTIP_DELAY, TOOLTIP_SKIP, Tip, Tips, Tooltipped};
pub use transition::{ARRIVAL, AccountTransition, Transition, TransitionKind, announce_arrival};

actions!(
    thelemail_overlay,
    [
        Dismiss,
        MenuNext,
        MenuPrev,
        MenuFirst,
        MenuLast,
        MenuRight,
        MenuLeft,
        MenuActivate,
        MenuBack,
        MenuExit,
        OpenContextMenu
    ]
);

pub(crate) const MODAL: &str = "ThelemailModal";
pub(crate) const MENU_CONTEXT: &str = "ThelemailMenu";
pub(crate) const CONTEXT_TARGET: &str = "ThelemailContextTarget";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Dismiss, Some(MODAL)),
        KeyBinding::new("down", MenuNext, Some(MENU_CONTEXT)),
        KeyBinding::new("up", MenuPrev, Some(MENU_CONTEXT)),
        KeyBinding::new("home", MenuFirst, Some(MENU_CONTEXT)),
        KeyBinding::new("end", MenuLast, Some(MENU_CONTEXT)),
        KeyBinding::new("pageup", MenuFirst, Some(MENU_CONTEXT)),
        KeyBinding::new("pagedown", MenuLast, Some(MENU_CONTEXT)),
        KeyBinding::new("right", MenuRight, Some(MENU_CONTEXT)),
        KeyBinding::new("left", MenuLeft, Some(MENU_CONTEXT)),
        KeyBinding::new("enter", MenuActivate, Some(MENU_CONTEXT)),
        KeyBinding::new("space", MenuActivate, Some(MENU_CONTEXT)),
        KeyBinding::new("escape", MenuBack, Some(MENU_CONTEXT)),
        KeyBinding::new("tab", MenuExit, Some(MENU_CONTEXT)),
        KeyBinding::new("shift-tab", MenuExit, Some(MENU_CONTEXT)),
        KeyBinding::new("shift-f10", OpenContextMenu, Some(CONTEXT_TARGET)),
        KeyBinding::new("menu", OpenContextMenu, Some(CONTEXT_TARGET)),
    ]);
    tooltip::register(cx);
    toast::register(cx);
    announce::register(cx);
}
