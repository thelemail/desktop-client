use std::rc::Rc;
use thelemail_ui::zoom::px;

use gpui_kit::{Pixels, Size, size};
use thelemail_core::mailbox::MailRow;
use thelemail_core::mailbox::buckets::{DayBounds, DayBucket, bucket_within};

use crate::router::MailSort;

pub const ROW_HEIGHT: f32 = 57.45;
pub const HEADER_HEIGHT: f32 = 38.75;
pub const FOOT_HEIGHT: f32 = 61.25;
pub const FOOT_RETRY_HEIGHT: f32 = 76.0;
const FRESH_SCAN: usize = 500;
const ANCHORS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Stream(u32),
    Sticky,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Header(DayBucket),
    Row(Source),
    Foot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Foot {
    None,
    Short,
    Retry,
}

#[derive(Clone)]
pub struct Layout {
    pub items: Vec<Item>,
    pub sizes: Rc<Vec<Size<Pixels>>>,
    pub origins: Vec<f32>,
    pub height: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            sizes: Rc::new(Vec::new()),
            origins: Vec::new(),
            height: 0.0,
        }
    }
}

pub struct Input<'a> {
    pub rows: &'a [MailRow],
    pub sticky: Option<(usize, &'a MailRow)>,
    pub sort: MailSort,
    pub grouped: bool,
    pub now_ms: i64,
    pub day: DayBounds,
    pub foot: Foot,
}

impl Layout {
    pub fn build(input: Input) -> Self {
        let mut buckets: [Vec<Source>; 3] = Default::default();
        let mut place = |row: &MailRow, source: Source| {
            let at = match bucket_within(row.epoch, input.now_ms, input.day) {
                DayBucket::Today => 0,
                DayBucket::ThisWeek => 1,
                DayBucket::Earlier => 2,
            };
            buckets[at].push(source);
        };
        let sticky_at = input.sticky.map(|(i, _)| i.min(input.rows.len()));
        for (i, row) in input.rows.iter().enumerate() {
            if sticky_at == Some(i)
                && let Some((_, sticky)) = input.sticky
            {
                place(sticky, Source::Sticky);
            }
            place(row, Source::Stream(i as u32));
        }
        if let Some((_, sticky)) = input.sticky
            && sticky_at == Some(input.rows.len())
        {
            place(sticky, Source::Sticky);
        }
        let mut order = DayBucket::ORDER;
        if input.sort == MailSort::Oldest {
            order.reverse();
        }
        let count = buckets.iter().map(Vec::len).sum::<usize>() + 4;
        let mut items = Vec::with_capacity(count);
        if !input.grouped {
            let sticky_at = input.sticky.map(|(i, _)| i.min(input.rows.len()));
            for i in 0..input.rows.len() {
                if sticky_at == Some(i) {
                    items.push(Item::Row(Source::Sticky));
                }
                items.push(Item::Row(Source::Stream(i as u32)));
            }
            if sticky_at == Some(input.rows.len()) {
                items.push(Item::Row(Source::Sticky));
            }
        }
        for bucket in order.into_iter().filter(|_| input.grouped) {
            let members = &buckets[match bucket {
                DayBucket::Today => 0,
                DayBucket::ThisWeek => 1,
                DayBucket::Earlier => 2,
            }];
            if members.is_empty() {
                continue;
            }
            items.push(Item::Header(bucket));
            items.extend(members.iter().map(|s| Item::Row(*s)));
        }
        if input.foot != Foot::None && !items.is_empty() {
            items.push(Item::Foot);
        }
        let mut sizes = Vec::with_capacity(items.len());
        let mut origins = Vec::with_capacity(items.len());
        let mut height = 0.0;
        for item in &items {
            let h = match item {
                Item::Header(_) => HEADER_HEIGHT,
                Item::Row(_) => ROW_HEIGHT,
                Item::Foot if input.foot == Foot::Retry => FOOT_RETRY_HEIGHT,
                Item::Foot => FOOT_HEIGHT,
            };
            origins.push(height);
            sizes.push(size(px(0.0), px(h)));
            height += h;
        }
        Self {
            items,
            sizes: Rc::new(sizes),
            origins,
            height,
        }
    }

    pub fn index_at(&self, y: f32) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        let i = self.origins.partition_point(|o| *o <= y);
        Some(i.saturating_sub(1))
    }

    pub fn header_at(&self, y: f32) -> Option<DayBucket> {
        let i = self.index_at(y)?;
        self.items[..=i].iter().rev().find_map(|item| match item {
            Item::Header(b) => Some(*b),
            _ => None,
        })
    }

    pub fn row_ids<'a>(&'a self, rows: &'a [MailRow], sticky: Option<&'a MailRow>) -> RowIds<'a> {
        RowIds {
            layout: self,
            rows,
            sticky,
            at: 0,
            back: self.items.len(),
            left: self
                .items
                .iter()
                .filter(|i| matches!(i, Item::Row(_)))
                .count(),
        }
    }

    pub fn row<'a>(
        &self,
        source: Source,
        rows: &'a [MailRow],
        sticky: Option<&'a MailRow>,
    ) -> Option<&'a MailRow> {
        match source {
            Source::Stream(i) => rows.get(i as usize),
            Source::Sticky => sticky,
        }
    }

    pub fn position_of(
        &self,
        id: &str,
        rows: &[MailRow],
        sticky: Option<&MailRow>,
    ) -> Option<usize> {
        self.items.iter().position(|item| match item {
            Item::Row(s) => self.row(*s, rows, sticky).is_some_and(|r| r.id == id),
            _ => false,
        })
    }

    pub fn anchors(
        &self,
        rows: &[MailRow],
        sticky: Option<&MailRow>,
        top: f32,
    ) -> Vec<(String, f32)> {
        let Some(first) = self.index_at(top) else {
            return Vec::new();
        };
        self.items[first..]
            .iter()
            .enumerate()
            .filter_map(|(k, item)| match item {
                Item::Row(s) => self
                    .row(*s, rows, sticky)
                    .map(|r| (r.id.clone(), self.origins[first + k] - top)),
                _ => None,
            })
            .take(ANCHORS)
            .collect()
    }

    pub fn restore(
        &self,
        rows: &[MailRow],
        sticky: Option<&MailRow>,
        anchors: &[(String, f32)],
    ) -> Option<f32> {
        anchors.iter().find_map(|(id, delta)| {
            self.position_of(id, rows, sticky)
                .map(|i| (self.origins[i] - delta).max(0.0))
        })
    }
}

pub struct RowIds<'a> {
    layout: &'a Layout,
    rows: &'a [MailRow],
    sticky: Option<&'a MailRow>,
    at: usize,
    back: usize,
    left: usize,
}

impl<'a> Iterator for RowIds<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        while self.at < self.back {
            let item = self.layout.items[self.at];
            self.at += 1;
            if let Item::Row(s) = item
                && let Some(r) = self.layout.row(s, self.rows, self.sticky)
            {
                self.left -= 1;
                return Some(r.id.as_str());
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl ExactSizeIterator for RowIds<'_> {}

impl Clone for RowIds<'_> {
    fn clone(&self) -> Self {
        Self {
            layout: self.layout,
            rows: self.rows,
            sticky: self.sticky,
            at: self.at,
            back: self.back,
            left: self.left,
        }
    }
}

pub fn arrivals(previous_top: &[String], rows: &[MailRow]) -> Vec<String> {
    if previous_top.is_empty() {
        return Vec::new();
    }
    let known = rows
        .iter()
        .take(FRESH_SCAN)
        .position(|r| previous_top.contains(&r.id));
    match known {
        Some(at) => rows[..at].iter().map(|r| r.id.clone()).collect(),
        None => Vec::new(),
    }
}

pub fn top_ids(rows: &[MailRow]) -> Vec<String> {
    rows.iter().take(ANCHORS).map(|r| r.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use thelemail_core::mailbox::row::{Direction, Sealed};
    use thelemail_core::mailbox::{MailFolder, buckets::day_bounds};

    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;
    const NOW: i64 = 1_796_039_600_000;

    fn row(id: &str, epoch: i64) -> MailRow {
        MailRow {
            id: id.into(),
            direction: Direction::Received,
            folder: MailFolder::INBOX,
            folder_id: None,
            returns_to_archive: false,
            from: String::new(),
            from_addr: String::new(),
            sender_mismatch: false,
            bimi_domain: None,
            unsubscribe: None,
            calendar_method: None,
            to: String::new(),
            recipients: Vec::new(),
            reply_to: None,
            epoch,
            subject: String::new(),
            snippet: String::new(),
            labels: Vec::new(),
            label_counts: None,
            unread: false,
            starred: false,
            snoozed_until: None,
            thread_count: None,
            thread_root_id: None,
            attachment_count: 0,
            sent_by: None,
            trust_tier: None,
            sealed: Sealed::Open,
        }
    }

    fn day() -> DayBounds {
        day_bounds(NOW, &jiff::tz::TimeZone::UTC)
    }

    fn build(rows: &[MailRow], sort: MailSort, foot: Foot) -> Layout {
        Layout::build(Input {
            rows,
            sticky: None,
            sort,
            grouped: true,
            now_ms: NOW,
            day: day(),
            foot,
        })
    }

    #[test]
    fn relevance_results_keep_their_order_without_day_headers() {
        let rows = rows();
        let layout = Layout::build(Input {
            rows: &rows,
            sticky: None,
            sort: MailSort::Newest,
            grouped: false,
            now_ms: NOW,
            day: day(),
            foot: Foot::Short,
        });
        assert!(layout.items.iter().all(|i| !matches!(i, Item::Header(_))));
        assert_eq!(layout.items.len(), rows.len() + 1);
        assert_eq!(layout.items[0], Item::Row(Source::Stream(0)));
    }

    fn rows() -> Vec<MailRow> {
        vec![
            row("a", NOW - HOUR),
            row("b", NOW - 30 * HOUR),
            row("c", NOW - 40 * HOUR),
            row("d", NOW - 300 * HOUR),
        ]
    }

    #[test]
    fn rows_are_grouped_under_day_headers_with_a_foot() {
        let r = rows();
        let layout = build(&r, MailSort::Newest, Foot::Short);
        assert_eq!(
            layout.items,
            vec![
                Item::Header(DayBucket::Today),
                Item::Row(Source::Stream(0)),
                Item::Header(DayBucket::ThisWeek),
                Item::Row(Source::Stream(1)),
                Item::Row(Source::Stream(2)),
                Item::Header(DayBucket::Earlier),
                Item::Row(Source::Stream(3)),
                Item::Foot,
            ]
        );
        let expected = 3.0 * HEADER_HEIGHT + 4.0 * ROW_HEIGHT + FOOT_HEIGHT;
        assert!((layout.height - expected).abs() < 0.01);
        assert_eq!(layout.sizes.len(), layout.items.len());
        assert_eq!(layout.origins[1], HEADER_HEIGHT);
    }

    #[test]
    fn oldest_first_reverses_the_bucket_order() {
        let mut r = rows();
        r.reverse();
        let layout = build(&r, MailSort::Oldest, Foot::None);
        assert_eq!(layout.items[0], Item::Header(DayBucket::Earlier));
        assert_eq!(*layout.items.last().unwrap(), Item::Row(Source::Stream(3)));
    }

    #[test]
    fn an_empty_list_has_no_foot() {
        assert!(build(&[], MailSort::Newest, Foot::Retry).items.is_empty());
    }

    #[test]
    fn the_sticky_open_row_keeps_its_place_and_bucket() {
        let r = rows();
        let gone = row("x", NOW - 35 * HOUR);
        let layout = Layout::build(Input {
            rows: &r,
            sticky: Some((2, &gone)),
            sort: MailSort::Newest,
            grouped: true,
            now_ms: NOW,
            day: day(),
            foot: Foot::None,
        });
        let ids: Vec<&str> = layout.row_ids(&r, Some(&gone)).collect();
        assert_eq!(ids, ["a", "b", "x", "c", "d"]);
        assert_eq!(layout.row_ids(&r, Some(&gone)).len(), 5);
    }

    #[test]
    fn lookups_find_the_item_and_header_under_an_offset() {
        let r = rows();
        let layout = build(&r, MailSort::Newest, Foot::None);
        assert_eq!(layout.index_at(0.0), Some(0));
        assert_eq!(layout.index_at(HEADER_HEIGHT + 1.0), Some(1));
        assert_eq!(
            layout.header_at(HEADER_HEIGHT + 1.0),
            Some(DayBucket::Today)
        );
        let y = layout.origins[4] + 1.0;
        assert_eq!(layout.header_at(y), Some(DayBucket::ThisWeek));
        assert_eq!(layout.position_of("c", &r, None), Some(4));
    }

    #[test]
    fn anchors_keep_the_first_surviving_row_in_place() {
        let r = rows();
        let before = build(&r, MailSort::Newest, Foot::None);
        let top = before.origins[3] + 10.0;
        let anchors = before.anchors(&r, None, top);
        assert_eq!(anchors[0].0, "b");
        assert_eq!(anchors.len(), 3);
        let mut next = vec![row("new", NOW - HOUR / 2)];
        next.extend(r.iter().filter(|x| x.id != "b").cloned());
        let after = build(&next, MailSort::Newest, Foot::None);
        let restored = after.restore(&next, None, &anchors).unwrap();
        let c = after.position_of("c", &next, None).unwrap();
        assert!((after.origins[c] - restored - anchors[1].1).abs() < 0.01);
    }

    #[test]
    fn only_rows_above_the_previous_top_are_arrivals() {
        let r = rows();
        let previous = top_ids(&r);
        let mut next = vec![row("n2", NOW), row("n1", NOW)];
        next.extend(r.iter().cloned());
        assert_eq!(arrivals(&previous, &next), ["n2", "n1"]);
        assert!(arrivals(&previous, &r).is_empty());
        assert!(arrivals(&[], &next).is_empty());
        let mut gone_top = vec![row("n", NOW)];
        gone_top.extend(r.iter().skip(1).cloned());
        assert_eq!(arrivals(&previous, &gone_top), ["n"]);
    }
}
