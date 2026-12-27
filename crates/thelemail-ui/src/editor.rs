mod a11y;
mod blocks;
mod element;
mod flow;
mod input;
mod paste;
mod picture;
mod spell;
mod toolbar;
mod view;

use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::{App, KeyBinding, actions};

pub use paste::{Pasted, pasted};
pub use spell::{SpellChecker, set_spell_checker};
pub use toolbar::{EditorToolbar, SignatureToggle};
pub use view::{
    EditorEvent, ImageResolver, RichClipboard, RichEditor, set_rich_clipboard, set_text_input_reset,
};

pub const CONTEXT: &str = "RichEditor";

actions!(
    rich_editor,
    [
        Backspace,
        DeleteForward,
        DeleteWordBackward,
        DeleteWordForward,
        DeleteLineBackward,
        DeleteLineForward,
        Newline,
        LineBreak,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        MoveWordLeft,
        MoveWordRight,
        SelectWordLeft,
        SelectWordRight,
        MoveLineStart,
        MoveLineEnd,
        SelectLineStart,
        SelectLineEnd,
        MoveDocStart,
        MoveDocEnd,
        SelectDocStart,
        SelectDocEnd,
        PastePlain,
        ToggleBold,
        ToggleItalic,
        ToggleUnderline,
        ToggleBulletList,
        ToggleOrderedList,
        ToggleQuote,
        EditLink,
        Indent,
        Outdent,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
}

fn bind(keys: &'static str, action: impl gpui_kit::Action) -> KeyBinding {
    KeyBinding::new(keys, action, Some(CONTEXT))
}

fn bindings() -> Vec<KeyBinding> {
    let mut list = vec![
        bind("backspace", Backspace),
        bind("shift-backspace", Backspace),
        bind("delete", DeleteForward),
        bind("enter", Newline),
        bind("shift-enter", LineBreak),
        bind("left", MoveLeft),
        bind("right", MoveRight),
        bind("up", MoveUp),
        bind("down", MoveDown),
        bind("shift-left", SelectLeft),
        bind("shift-right", SelectRight),
        bind("shift-up", SelectUp),
        bind("shift-down", SelectDown),
        bind("home", MoveLineStart),
        bind("end", MoveLineEnd),
        bind("shift-home", SelectLineStart),
        bind("shift-end", SelectLineEnd),
        bind("tab", Indent),
        bind("shift-tab", Outdent),
    ];
    if cfg!(target_os = "macos") {
        list.extend([
            bind("ctrl-d", DeleteForward),
            bind("ctrl-h", Backspace),
            bind("alt-backspace", DeleteWordBackward),
            bind("alt-delete", DeleteWordForward),
            bind("cmd-backspace", DeleteLineBackward),
            bind("cmd-delete", DeleteLineForward),
            bind("ctrl-k", DeleteLineForward),
            bind("alt-left", MoveWordLeft),
            bind("alt-right", MoveWordRight),
            bind("shift-alt-left", SelectWordLeft),
            bind("shift-alt-right", SelectWordRight),
            bind("cmd-left", MoveLineStart),
            bind("cmd-right", MoveLineEnd),
            bind("ctrl-a", MoveLineStart),
            bind("ctrl-e", MoveLineEnd),
            bind("shift-cmd-left", SelectLineStart),
            bind("shift-cmd-right", SelectLineEnd),
            bind("cmd-up", MoveDocStart),
            bind("cmd-down", MoveDocEnd),
            bind("shift-cmd-up", SelectDocStart),
            bind("shift-cmd-down", SelectDocEnd),
            bind("ctrl-p", MoveUp),
            bind("ctrl-n", MoveDown),
            bind("ctrl-b", MoveLeft),
            bind("ctrl-f", MoveRight),
            bind("cmd-c", Copy),
            bind("cmd-x", Cut),
            bind("cmd-v", Paste),
            bind("shift-cmd-v", PastePlain),
            bind("alt-shift-cmd-v", PastePlain),
            bind("cmd-z", Undo),
            bind("shift-cmd-z", Redo),
            bind("cmd-a", SelectAll),
            bind("cmd-b", ToggleBold),
            bind("cmd-i", ToggleItalic),
            bind("cmd-u", ToggleUnderline),
            bind("shift-cmd-8", ToggleBulletList),
            bind("shift-cmd-7", ToggleOrderedList),
            bind("shift-cmd-b", ToggleQuote),
            bind("cmd-k", EditLink),
        ]);
    } else {
        list.extend([
            bind("ctrl-backspace", DeleteWordBackward),
            bind("ctrl-delete", DeleteWordForward),
            bind("ctrl-left", MoveWordLeft),
            bind("ctrl-right", MoveWordRight),
            bind("shift-ctrl-left", SelectWordLeft),
            bind("shift-ctrl-right", SelectWordRight),
            bind("ctrl-home", MoveDocStart),
            bind("ctrl-end", MoveDocEnd),
            bind("shift-ctrl-home", SelectDocStart),
            bind("shift-ctrl-end", SelectDocEnd),
            bind("ctrl-c", Copy),
            bind("ctrl-insert", Copy),
            bind("ctrl-x", Cut),
            bind("shift-delete", Cut),
            bind("ctrl-v", Paste),
            bind("shift-insert", Paste),
            bind("shift-ctrl-v", PastePlain),
            bind("ctrl-z", Undo),
            bind("ctrl-y", Redo),
            bind("shift-ctrl-z", Redo),
            bind("ctrl-a", SelectAll),
            bind("ctrl-b", ToggleBold),
            bind("ctrl-i", ToggleItalic),
            bind("ctrl-u", ToggleUnderline),
            bind("shift-ctrl-8", ToggleBulletList),
            bind("shift-ctrl-7", ToggleOrderedList),
            bind("shift-ctrl-b", ToggleQuote),
            bind("ctrl-k", EditLink),
        ]);
    }
    list
}
