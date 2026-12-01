use std::collections::HashSet;

use thelemail_core::api::messages::{MailSelector, SelectionCount};
use thelemail_ui::choice::Mark;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matching {
    pub selector: MailSelector,
    pub count: SelectionCount,
}

#[derive(Debug, Default)]
pub struct Selection {
    checked: HashSet<String>,
    anchor: Option<String>,
    cursor: Option<String>,
    matching: Option<Matching>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.checked.is_empty() && self.matching.is_none()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.matching.is_some() || self.checked.contains(id)
    }

    pub fn matching(&self) -> Option<&Matching> {
        self.matching.as_ref()
    }

    pub fn len(&self) -> usize {
        self.checked.len()
    }

    pub fn toggle(&mut self, id: &str) {
        self.matching = None;
        if !self.checked.remove(id) {
            self.checked.insert(id.to_owned());
        }
        self.anchor = Some(id.to_owned());
        self.cursor = Some(id.to_owned());
    }

    pub fn range<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>, id: &str) {
        let ids: Vec<&str> = ids.into_iter().collect();
        let from = self
            .anchor
            .as_deref()
            .and_then(|a| ids.iter().position(|x| *x == a));
        let to = ids.iter().position(|x| *x == id);
        let (Some(from), Some(to)) = (from, to) else {
            self.toggle(id);
            return;
        };
        self.matching = None;
        let on = !self.checked.contains(id);
        for x in &ids[from.min(to)..=from.max(to)] {
            if on {
                self.checked.insert((*x).to_owned());
            } else {
                self.checked.remove(*x);
            }
        }
        self.anchor = Some(id.to_owned());
        self.cursor = Some(id.to_owned());
    }

    pub fn toggle_at<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        open: Option<&str>,
    ) -> Option<String> {
        let ids: Vec<&str> = ids.into_iter().collect();
        let target = self
            .cursor
            .as_deref()
            .filter(|c| ids.contains(c))
            .or(open.filter(|o| ids.contains(o)))
            .or(ids.first().copied())?
            .to_owned();
        self.toggle(&target);
        Some(target)
    }

    pub fn extend<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        forward: bool,
        open: Option<&str>,
    ) -> Option<String> {
        let ids: Vec<&str> = ids.into_iter().collect();
        let start = self
            .cursor
            .as_deref()
            .or(open)
            .and_then(|s| ids.iter().position(|x| *x == s));
        self.matching = None;
        let Some(at) = start else {
            let first = if forward { ids.first() } else { ids.last() };
            let id = (*first?).to_owned();
            self.checked.insert(id.clone());
            self.anchor = Some(id.clone());
            self.cursor = Some(id.clone());
            return Some(id);
        };
        let here = ids[at].to_owned();
        if !self.checked.contains(&here) {
            self.checked.insert(here.clone());
            self.anchor = Some(here.clone());
        }
        if self.anchor.is_none() {
            self.anchor = Some(here.clone());
        }
        let next = if forward {
            ids.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|p| ids.get(p))
        };
        let Some(next) = next.map(|s| (*s).to_owned()) else {
            self.cursor = Some(here.clone());
            return Some(here);
        };
        if self.checked.contains(&next) && self.anchor.as_deref() != Some(here.as_str()) {
            self.checked.remove(&here);
        } else {
            self.checked.insert(next.clone());
        }
        self.cursor = Some(next.clone());
        Some(next)
    }

    pub fn all<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        self.matching = None;
        self.checked = ids.into_iter().map(str::to_owned).collect();
        self.anchor = None;
    }

    pub fn select_matching(&mut self, matching: Matching) {
        self.matching = Some(matching);
    }

    pub fn clear(&mut self) {
        self.checked.clear();
        self.anchor = None;
        self.cursor = None;
        self.matching = None;
    }

    pub fn prune<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) -> bool {
        let live: HashSet<&str> = ids.into_iter().collect();
        let before = self.checked.len();
        self.checked.retain(|id| live.contains(id.as_str()));
        if self.anchor.as_deref().is_some_and(|a| !live.contains(a)) {
            self.anchor = None;
        }
        if self.cursor.as_deref().is_some_and(|c| !live.contains(c)) {
            self.cursor = None;
        }
        before != self.checked.len()
    }

    pub fn all_checked<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> bool {
        let mut any = false;
        for id in ids {
            if !self.checked.contains(id) {
                return false;
            }
            any = true;
        }
        any
    }

    pub fn mark<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Mark {
        if self.matching.is_some() || self.all_checked(ids) {
            Mark::On
        } else if self.checked.is_empty() {
            Mark::Off
        } else {
            Mark::Mixed
        }
    }

    pub fn ordered<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        ids.into_iter()
            .filter(|id| self.checked.contains(*id))
            .map(str::to_owned)
            .collect()
    }
}

pub fn offer_matching(
    all_checked: bool,
    exhausted: bool,
    has_selector: bool,
    matching: bool,
    job: bool,
) -> bool {
    has_selector && all_checked && !exhausted && !matching && !job
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [&str; 5] = ["a", "b", "c", "d", "e"];

    fn ids() -> impl Iterator<Item = &'static str> {
        IDS.iter().copied()
    }

    fn picked(s: &Selection) -> Vec<String> {
        s.ordered(ids())
    }

    fn matching() -> Matching {
        Matching {
            selector: MailSelector::default(),
            count: SelectionCount {
                units: 40,
                messages: 52,
                label_counts: Default::default(),
                as_of: "t".into(),
            },
        }
    }

    #[test]
    fn a_toggle_flips_one_row_and_moves_the_anchor() {
        let mut s = Selection::default();
        s.toggle("b");
        s.toggle("d");
        assert_eq!(picked(&s), ["b", "d"]);
        s.toggle("b");
        assert_eq!(picked(&s), ["d"]);
        assert_eq!(s.cursor.as_deref(), Some("b"));
    }

    #[test]
    fn a_shift_range_takes_its_state_from_the_clicked_row() {
        let mut s = Selection::default();
        s.toggle("b");
        s.range(ids(), "d");
        assert_eq!(picked(&s), ["b", "c", "d"]);
        s.range(ids(), "c");
        assert_eq!(picked(&s), ["b"]);
    }

    #[test]
    fn a_range_without_an_anchor_is_a_toggle() {
        let mut s = Selection::default();
        s.range(ids(), "c");
        assert_eq!(picked(&s), ["c"]);
        s.all(ids());
        s.range(ids(), "a");
        assert_eq!(picked(&s), ["b", "c", "d", "e"]);
    }

    #[test]
    fn shift_arrows_grow_and_shrink_from_the_open_row() {
        let mut s = Selection::default();
        assert_eq!(s.extend(ids(), true, Some("b")), Some("c".into()));
        assert_eq!(picked(&s), ["b", "c"]);
        s.extend(ids(), true, Some("b"));
        assert_eq!(picked(&s), ["b", "c", "d"]);
        s.extend(ids(), false, Some("b"));
        assert_eq!(picked(&s), ["b", "c"]);
        s.extend(ids(), false, Some("b"));
        s.extend(ids(), false, Some("b"));
        assert_eq!(picked(&s), ["a", "b"]);
        assert_eq!(s.extend(ids(), false, Some("b")), Some("a".into()));
    }

    #[test]
    fn shift_arrows_with_nothing_open_start_at_the_edge() {
        let mut s = Selection::default();
        s.extend(ids(), false, None);
        assert_eq!(picked(&s), ["e"]);
    }

    #[test]
    fn x_toggles_the_cursor_then_the_open_row() {
        let mut s = Selection::default();
        assert_eq!(s.toggle_at(ids(), Some("c")), Some("c".into()));
        assert_eq!(s.toggle_at(ids(), Some("a")), Some("c".into()));
        assert!(s.is_empty());
        assert_eq!(Selection::default().toggle_at([], None), None);
    }

    #[test]
    fn the_header_box_is_mixed_until_every_row_is_checked() {
        let mut s = Selection::default();
        assert_eq!(s.mark(ids()), Mark::Off);
        s.toggle("a");
        assert_eq!(s.mark(ids()), Mark::Mixed);
        s.all(ids());
        assert_eq!(s.mark(ids()), Mark::On);
        assert!(s.all_checked(ids()));
        assert!(!s.all_checked(std::iter::empty()));
    }

    #[test]
    fn every_row_reads_checked_while_all_matching_is_selected() {
        let mut s = Selection::default();
        s.all(ids());
        s.select_matching(matching());
        assert!(s.contains("zz"));
        assert_eq!(s.mark(["a"]), Mark::On);
        s.toggle("a");
        assert!(s.matching().is_none());
        assert_eq!(picked(&s), ["b", "c", "d", "e"]);
    }

    #[test]
    fn rows_that_leave_the_list_drop_out_of_the_selection() {
        let mut s = Selection::default();
        s.all(ids());
        s.toggle("c");
        s.toggle("c");
        assert!(s.prune(["a", "b", "d"]));
        assert_eq!(picked(&s), ["a", "b", "d"]);
        assert_eq!(s.cursor, None);
        assert!(!s.prune(["a", "b", "d"]));
    }

    #[test]
    fn all_matching_is_offered_only_for_a_full_page_of_a_longer_view() {
        assert!(offer_matching(true, false, true, false, false));
        assert!(!offer_matching(false, false, true, false, false));
        assert!(!offer_matching(true, true, true, false, false));
        assert!(!offer_matching(true, false, false, false, false));
        assert!(!offer_matching(true, false, true, true, false));
        assert!(!offer_matching(true, false, true, false, true));
    }
}
