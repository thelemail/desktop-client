use std::ops::Range;

use gpui_kit::Pixels;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extent {
    pub height: Pixels,
    pub known: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot {
    Row(usize),
    Gap(Pixels),
}

pub fn top_of(rows: &[Extent], ix: usize) -> Pixels {
    rows.iter()
        .take(ix)
        .fold(Pixels::ZERO, |top, row| top + row.height)
}

pub fn slots(rows: &[Extent], pinned: Option<usize>, near: &[Range<Pixels>]) -> Vec<Slot> {
    let mut out = Vec::new();
    let mut top = Pixels::ZERO;
    for (ix, row) in rows.iter().enumerate() {
        let bottom = top + row.height;
        let wanted = !row.known
            || pinned == Some(ix)
            || near
                .iter()
                .any(|range| top <= range.end && range.start <= bottom);
        if wanted {
            out.push(Slot::Row(ix));
        } else if let Some(Slot::Gap(height)) = out.last_mut() {
            *height += row.height;
        } else {
            out.push(Slot::Gap(row.height));
        }
        top = bottom;
    }
    out
}

pub fn window(rows: &[Extent], scrolled: Pixels, lead: Pixels, height: Pixels) -> Range<Pixels> {
    let start = scrolled
        .min(top_of(rows, rows.len()))
        .max(Pixels::ZERO - lead);
    start - height..start + height * 2.
}

pub fn within(viewport: Range<Pixels>, caret: Range<Pixels>) -> bool {
    viewport.start <= caret.start && caret.end <= viewport.end
}

pub fn reveal(
    offset: Pixels,
    viewport: Range<Pixels>,
    caret: Range<Pixels>,
    margin: Pixels,
) -> Pixels {
    let room = viewport.end - viewport.start - (caret.end - caret.start);
    let margin = margin.min(room / 2.).max(Pixels::ZERO);
    let above = viewport.start + margin - (caret.start + offset);
    let below = caret.end + offset - (viewport.end - margin);
    let moved = if above > Pixels::ZERO {
        offset + above
    } else if below > Pixels::ZERO {
        offset - below
    } else {
        offset
    };
    moved.min(Pixels::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::px;

    fn known(heights: &[f32]) -> Vec<Extent> {
        heights
            .iter()
            .map(|height| Extent {
                height: px(*height),
                known: true,
            })
            .collect()
    }

    fn span(slots: &[Slot], rows: &[Extent]) -> Pixels {
        slots.iter().fold(Pixels::ZERO, |sum, slot| {
            sum + match slot {
                Slot::Row(ix) => rows[*ix].height,
                Slot::Gap(height) => *height,
            }
        })
    }

    #[test]
    fn rows_outside_the_view_collapse_without_changing_the_height() {
        let rows = known(&[24.0; 100]);
        let near = px(480.)..px(720.);
        let slots = slots(&rows, None, std::slice::from_ref(&near));
        assert_eq!(span(&slots, &rows), px(2400.));
        assert_eq!(slots.first(), Some(&Slot::Gap(px(456.))));
        assert!(slots.contains(&Slot::Row(20)));
        assert!(slots.contains(&Slot::Row(29)));
        assert!(!slots.contains(&Slot::Row(60)));
    }

    #[test]
    fn unmeasured_and_pinned_rows_are_always_laid_out() {
        let mut rows = known(&[24.0; 100]);
        rows[70].known = false;
        let near = px(0.)..px(48.);
        let slots = slots(&rows, Some(90), std::slice::from_ref(&near));
        assert!(slots.contains(&Slot::Row(70)));
        assert!(slots.contains(&Slot::Row(90)));
        assert!(!slots.contains(&Slot::Row(50)));
        assert_eq!(span(&slots, &rows), px(2400.));
    }

    #[test]
    fn scrolling_past_either_end_still_lays_out_the_nearest_rows() {
        let rows = known(&[24.0; 100]);
        let above = window(&rows, px(-3000.), px(190.), px(500.));
        assert!(slots(&rows, None, &[above]).contains(&Slot::Row(0)));
        let below = window(&rows, px(9000.), px(190.), px(500.));
        assert!(slots(&rows, None, &[below]).contains(&Slot::Row(99)));
    }

    #[test]
    fn a_visible_caret_does_not_scroll() {
        let offset = reveal(px(-30.), px(100.)..px(300.), px(200.)..px(220.), px(12.));
        assert_eq!(offset, px(-30.));
    }

    #[test]
    fn a_caret_past_an_edge_lands_on_the_margin() {
        let view = px(100.)..px(300.);
        let down = reveal(px(0.), view.clone(), px(310.)..px(330.), px(12.));
        assert_eq!(px(330.) + down, px(288.));
        let up = reveal(px(-400.), view, px(310.)..px(330.), px(12.));
        assert_eq!(px(310.) + up, px(112.));
    }

    #[test]
    fn a_caret_near_the_start_never_scrolls_above_the_content() {
        let offset = reveal(px(-20.), px(100.)..px(300.), px(100.)..px(120.), px(12.));
        assert_eq!(offset, px(0.));
    }

    #[test]
    fn a_view_shorter_than_the_margins_still_shows_the_caret() {
        let view = px(100.)..px(130.);
        let offset = reveal(px(0.), view.clone(), px(400.)..px(420.), px(12.));
        assert!(px(400.) + offset >= view.start);
        assert!(px(420.) + offset <= view.end);
    }
}
