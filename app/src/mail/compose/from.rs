use std::time::{Duration, Instant};

use gpui_kit::{Context, KeyDownEvent, Window};

use super::session::Compose;

const TYPEAHEAD_RESET: Duration = Duration::from_millis(600);
pub const FILTER_FROM: usize = 7;

pub fn wrap(current: Option<usize>, count: usize, down: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    Some(match (current, down) {
        (None, true) => 0,
        (None, false) => count - 1,
        (Some(i), true) => (i + 1) % count,
        (Some(i), false) => (i + count - 1) % count,
    })
}

pub fn typeahead(names: &[(String, String)], from: usize, typed: &str) -> Option<usize> {
    if names.is_empty() || typed.is_empty() {
        return None;
    }
    let needle = typed.to_lowercase();
    let start = if typed.chars().count() == 1 { 1 } else { 0 };
    (start..=names.len())
        .map(|step| (from + step) % names.len())
        .find(|&i| {
            let (name, email) = &names[i];
            name.to_lowercase().starts_with(&needle) || email.to_lowercase().starts_with(&needle)
        })
}

impl Compose {
    pub(super) fn sender_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.from_open {
            return;
        }
        let stroke = &event.keystroke;
        let mods = stroke.modifiers;
        if mods.platform || mods.control || mods.alt {
            return;
        }
        let shown = self.sender_shown(cx);
        let filterable = self.options(cx).len() >= FILTER_FROM;
        let mut handled = true;
        match stroke.key.as_str() {
            "down" => self.from_cursor = wrap(self.from_cursor, shown.len(), true),
            "up" => {
                if filterable && self.from_cursor.is_none_or(|i| i == 0) {
                    self.from_cursor = None;
                    self.from_query.update(cx, |q, cx| q.focus(window, cx));
                } else {
                    self.from_cursor = wrap(self.from_cursor, shown.len(), false);
                }
            }
            "home" if !shown.is_empty() => self.from_cursor = Some(0),
            "end" if !shown.is_empty() => self.from_cursor = Some(shown.len() - 1),
            "enter" => match self.from_cursor.and_then(|i| shown.get(i)) {
                Some(pick) => {
                    let email = pick.email.clone();
                    self.pick_from(&email, window, cx);
                }
                None => handled = false,
            },
            "tab" => {
                self.from_open = false;
                handled = false;
            }
            _ => match stroke.key_char.as_deref() {
                Some(ch)
                    if !filterable && ch.chars().all(|c| !c.is_whitespace()) && !ch.is_empty() =>
                {
                    let now = Instant::now();
                    let (typed, at) = &mut self.from_typed;
                    if now.duration_since(*at) > TYPEAHEAD_RESET {
                        typed.clear();
                    }
                    typed.push_str(&ch.to_lowercase());
                    *at = now;
                    let names: Vec<(String, String)> = shown
                        .iter()
                        .map(|o| (o.name.clone(), o.email.clone()))
                        .collect();
                    if let Some(i) = typeahead(&names, self.from_cursor.unwrap_or(0), typed) {
                        self.from_cursor = Some(i);
                    }
                }
                _ => handled = false,
            },
        }
        if handled {
            cx.stop_propagation();
            window.prevent_default();
        }
        cx.notify();
    }

    pub(super) fn trigger_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.from_open || !matches!(event.keystroke.key.as_str(), "down" | "up") {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        self.from_open = true;
        let options = self.options(cx);
        if options.len() >= FILTER_FROM {
            self.from_query.update(cx, |q, cx| q.focus(window, cx));
        } else {
            let current = self.ident(cx).email;
            self.from_cursor = options.iter().position(|o| o.email == current).or(Some(0));
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_wrap_around_the_list() {
        assert_eq!(wrap(None, 3, true), Some(0));
        assert_eq!(wrap(None, 3, false), Some(2));
        assert_eq!(wrap(Some(2), 3, true), Some(0));
        assert_eq!(wrap(Some(0), 3, false), Some(2));
        assert_eq!(wrap(Some(0), 0, true), None);
    }

    #[test]
    fn type_ahead_moves_past_the_current_item_on_a_single_letter() {
        let names = vec![
            ("Ada".to_owned(), "ada@x.y".to_owned()),
            ("Abe".to_owned(), "abe@x.y".to_owned()),
            ("Team".to_owned(), "team@x.y".to_owned()),
        ];
        assert_eq!(typeahead(&names, 0, "a"), Some(1));
        assert_eq!(typeahead(&names, 1, "a"), Some(0));
        assert_eq!(typeahead(&names, 0, "ad"), Some(0));
        assert_eq!(typeahead(&names, 0, "te"), Some(2));
        assert_eq!(typeahead(&names, 0, "zz"), None);
    }
}
