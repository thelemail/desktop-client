use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{AnyWindowHandle, App, ElementId, Global, Window};

use super::dialog::Action;

#[derive(Clone, Default)]
struct Open(Rc<RefCell<HashMap<(AnyWindowHandle, ElementId), Action>>>);

impl Global for Open {}

pub(crate) fn track(id: &ElementId, open: bool, close: Action, window: &mut Window, cx: &mut App) {
    let key = (window.window_handle(), id.clone());
    let registry = cx.default_global::<Open>().clone();
    let mut entries = registry.0.borrow_mut();
    if open {
        entries.insert(key, close);
    } else {
        entries.remove(&key);
    }
}

pub(crate) fn settle(id: &ElementId, open: bool, close: Action, window: &mut Window, cx: &mut App) {
    if open && !window.is_window_active() {
        track(id, false, close.clone(), window, cx);
        window.defer(cx, move |window, cx| close(window, cx));
        return;
    }
    track(id, open, close, window, cx);
}

pub fn press_outside(window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let closers: Vec<Action> = cx
        .try_global::<Open>()
        .map(|open| {
            open.0
                .borrow()
                .iter()
                .filter(|((w, _), _)| *w == handle)
                .map(|(_, close)| close.clone())
                .collect()
        })
        .unwrap_or_default();
    for close in closers {
        close(window, cx);
    }
}
