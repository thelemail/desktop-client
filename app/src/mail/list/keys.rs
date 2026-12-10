#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Next,
    Prev,
    First,
    Close,
    Compose,
    Move,
    Label,
    Toggle,
    ExtendNext,
    ExtendPrev,
    SelectAll,
    ClearSelection,
    Read,
}

pub const BLOCKING_CONTEXTS: [&str; 6] = [
    "Input",
    "MailNav",
    "Compose",
    "ThelemailModal",
    "ThelemailMenu",
    "ThelemailContextTarget",
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub control: bool,
    pub platform: bool,
    pub alt: bool,
    pub shift: bool,
    pub secondary: bool,
}

pub fn blocked<'a>(contexts: impl IntoIterator<Item = &'a str>) -> bool {
    contexts.into_iter().any(|c| BLOCKING_CONTEXTS.contains(&c))
}

pub fn shortcut(key: &str, mods: Mods, has_open: bool, selecting: bool) -> Option<Shortcut> {
    if mods.secondary && !mods.alt && !mods.shift && key == "a" {
        return Some(Shortcut::SelectAll);
    }
    if mods.control || mods.platform || mods.alt {
        return None;
    }
    let letter = |s| (!mods.shift).then_some(s);
    match key {
        "escape" if selecting => Some(Shortcut::ClearSelection),
        "escape" if has_open => Some(Shortcut::Close),
        "down" if mods.shift => Some(Shortcut::ExtendNext),
        "up" if mods.shift => Some(Shortcut::ExtendPrev),
        "down" => Some(Shortcut::Next),
        "up" => Some(Shortcut::Prev),
        "x" => letter(Shortcut::Toggle),
        "enter" if !has_open => Some(Shortcut::First),
        "enter" => Some(Shortcut::Read),
        "c" => letter(Shortcut::Compose),
        "v" => letter(Shortcut::Move),
        "l" => letter(Shortcut::Label),
        _ => None,
    }
}

pub fn step<'a>(
    ids: impl ExactSizeIterator<Item = &'a str> + Clone,
    open: Option<&str>,
    shortcut: Shortcut,
) -> Option<usize> {
    let len = ids.len();
    if len == 0 {
        return None;
    }
    let at = open.and_then(|open| ids.clone().position(|id| id == open));
    match (shortcut, open, at) {
        (Shortcut::First, _, _) => Some(0),
        (Shortcut::Next, None, _) => Some(0),
        (Shortcut::Prev, None, _) => Some(len - 1),
        (Shortcut::Next | Shortcut::Prev, Some(_), None) => Some(0),
        (Shortcut::Next, Some(_), Some(i)) => (i + 1 < len).then_some(i + 1),
        (Shortcut::Prev, Some(_), Some(i)) => i.checked_sub(1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 3] = ["a", "b", "c"];

    fn go(open: Option<&str>, s: Shortcut) -> Option<usize> {
        step(IDS.iter().copied(), open, s)
    }

    #[test]
    fn arrows_open_the_neighbour_and_stop_at_the_ends() {
        assert_eq!(go(None, Shortcut::Next), Some(0));
        assert_eq!(go(None, Shortcut::Prev), Some(2));
        assert_eq!(go(Some("a"), Shortcut::Next), Some(1));
        assert_eq!(go(Some("c"), Shortcut::Next), None);
        assert_eq!(go(Some("b"), Shortcut::Prev), Some(0));
        assert_eq!(go(Some("a"), Shortcut::Prev), None);
        assert_eq!(go(Some("gone"), Shortcut::Next), Some(0));
        assert_eq!(go(Some("gone"), Shortcut::Prev), Some(0));
        assert_eq!(go(None, Shortcut::First), Some(0));
        assert_eq!(step(std::iter::empty(), None, Shortcut::Next), None);
    }

    #[test]
    fn keys_map_like_the_web_list() {
        let none = Mods::default();
        assert_eq!(shortcut("down", none, false, false), Some(Shortcut::Next));
        assert_eq!(shortcut("up", none, true, false), Some(Shortcut::Prev));
        assert_eq!(shortcut("enter", none, false, false), Some(Shortcut::First));
        assert_eq!(shortcut("enter", none, true, false), Some(Shortcut::Read));
        assert_eq!(shortcut("escape", none, true, false), Some(Shortcut::Close));
        assert_eq!(shortcut("escape", none, false, false), None);
        assert_eq!(shortcut("c", none, false, false), Some(Shortcut::Compose));
        assert_eq!(shortcut("v", none, true, false), Some(Shortcut::Move));
        assert_eq!(shortcut("l", none, true, false), Some(Shortcut::Label));
        assert_eq!(shortcut("q", none, true, false), None);
    }

    #[test]
    fn selection_keys_toggle_extend_select_all_and_clear() {
        let none = Mods::default();
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let secondary = Mods {
            platform: true,
            secondary: true,
            ..Mods::default()
        };
        assert_eq!(shortcut("x", none, true, false), Some(Shortcut::Toggle));
        assert_eq!(shortcut("x", shift, true, false), None);
        assert_eq!(
            shortcut("down", shift, false, false),
            Some(Shortcut::ExtendNext)
        );
        assert_eq!(
            shortcut("up", shift, true, true),
            Some(Shortcut::ExtendPrev)
        );
        assert_eq!(
            shortcut("a", secondary, false, false),
            Some(Shortcut::SelectAll)
        );
        assert_eq!(shortcut("a", none, false, false), None);
        assert_eq!(
            shortcut("escape", none, true, true),
            Some(Shortcut::ClearSelection)
        );
        assert_eq!(
            shortcut("escape", none, false, true),
            Some(Shortcut::ClearSelection)
        );
    }

    #[test]
    fn modifiers_and_capitals_never_trigger_a_shortcut() {
        for mods in [
            Mods {
                control: true,
                ..Mods::default()
            },
            Mods {
                platform: true,
                ..Mods::default()
            },
            Mods {
                alt: true,
                ..Mods::default()
            },
        ] {
            assert_eq!(shortcut("down", mods, true, false), None);
            assert_eq!(shortcut("c", mods, true, false), None);
            assert_eq!(shortcut("a", mods, true, false), None);
        }
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert_eq!(shortcut("c", shift, false, false), None);
    }

    #[test]
    fn typing_menus_dialogs_navigation_and_compose_block_shortcuts() {
        assert!(blocked(["Workspace", "Input"]));
        assert!(blocked(["MailNav"]));
        assert!(blocked(["Compose"]));
        assert!(blocked(["ThelemailModal"]));
        assert!(!blocked(["Workspace", "MailList"]));
    }
}
