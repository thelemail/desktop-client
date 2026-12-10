use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, FontWeight, ImageSource, InteractiveElement, IntoElement, ListAlignment,
    ListOffset, ListState, ParentElement, RenderImage, Role, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, div, img, list, white,
};
use smallvec::SmallVec;
use thelemail_core::attachments::pdf::Session;
use thelemail_i18n::m;
use thelemail_ui::a11y::keyed_focus;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_PILL, RADIUS_XS, ShadowToken};

use super::Reader;

pub const ZOOM: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];
pub const DEFAULT_ZOOM: usize = 2;
pub const RAIL: f32 = 132.0;
const GUTTER: f32 = 48.0;
const MAX_FIT: f32 = 2.0;
const GAP: f32 = 16.0;
const TOP: f32 = 20.0;
const BOTTOM: f32 = 72.0;
const MARGIN: f32 = 800.0;
const THUMB: f32 = 88.0;
const THUMB_TOP: f32 = 12.0;
const THUMB_LABEL: f32 = 16.0;
const THUMB_SPACE: f32 = 4.0;
const THUMB_GAP: f32 = 14.0;
const THUMB_MARGIN: f32 = 400.0;
const PAGE_BUDGET: usize = 192 * 1024 * 1024;
const THUMB_BUDGET: usize = 32 * 1024 * 1024;
const RESCALE: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Page,
    Thumb,
}

struct Painted {
    image: Arc<RenderImage>,
    scale: f32,
    bytes: usize,
}

pub struct PdfDoc {
    session: Session,
    sizes: Option<Rc<Vec<(f32, f32)>>>,
    zoom: usize,
    fit: f32,
    dpr: f32,
    pages: ListState,
    rail: ListState,
    painted: HashMap<(Kind, u32), Painted>,
    failed: HashSet<(Kind, u32)>,
    inflight: HashMap<u64, (Kind, u32, f32)>,
    asked: HashMap<(Kind, u32), u64>,
    next_id: u64,
    current: usize,
}

pub fn fit_for(first_width: f32, column: f32) -> f32 {
    if first_width <= 0.0 {
        return 1.0;
    }
    ((column - GUTTER) / first_width).clamp(0.05, MAX_FIT)
}

pub fn page_extent(index: usize, count: usize, height: f32, scale: f32) -> f32 {
    let top = if index == 0 { TOP } else { 0.0 };
    let bottom = if index + 1 == count { BOTTOM } else { GAP };
    height * scale + top + bottom
}

pub fn thumb_height(width: f32, height: f32) -> f32 {
    if width <= 0.0 {
        return THUMB;
    }
    THUMB * height / width
}

pub fn thumb_extent(index: usize, width: f32, height: f32) -> f32 {
    let top = if index == 0 { THUMB_TOP } else { 0.0 };
    top + thumb_height(width, height) + THUMB_SPACE + THUMB_LABEL + THUMB_GAP
}

pub fn wanted(
    extent: impl Fn(usize) -> f32,
    count: usize,
    top: usize,
    offset: f32,
    viewport: f32,
    margin: f32,
) -> Range<usize> {
    if count == 0 {
        return 0..0;
    }
    let top = top.min(count - 1);
    let mut start = top;
    let mut above = offset;
    while start > 0 && above < margin {
        start -= 1;
        above += extent(start);
    }
    let mut end = top;
    let mut y = -offset;
    while end < count && y < viewport + margin {
        y += extent(end);
        end += 1;
    }
    start..end.max(top + 1)
}

pub fn current_page(
    extent: impl Fn(usize) -> f32,
    count: usize,
    top: usize,
    offset: f32,
    viewport: f32,
) -> usize {
    if count == 0 {
        return 0;
    }
    let line = offset + viewport / 3.0;
    let mut page = top.min(count - 1);
    let mut y = 0.0;
    let mut index = page;
    while index < count {
        if y > line {
            break;
        }
        page = index;
        y += extent(index);
        index += 1;
    }
    page
}

pub fn stale(painted: f32, wanted: f32) -> bool {
    wanted > 0.0 && ((painted - wanted).abs() / wanted) > RESCALE
}

pub fn evictions(entries: &[(u32, usize)], keep: &Range<usize>, budget: usize) -> Vec<u32> {
    let mut total: usize = entries.iter().map(|(_, b)| b).sum();
    if total <= budget {
        return Vec::new();
    }
    let distance = |page: u32| {
        let page = page as usize;
        if keep.contains(&page) {
            0
        } else if page < keep.start {
            keep.start - page
        } else {
            page + 1 - keep.end
        }
    };
    let mut candidates: Vec<_> = entries
        .iter()
        .filter(|(page, _)| distance(*page) > 0)
        .copied()
        .collect();
    candidates.sort_by_key(|(page, _)| std::cmp::Reverse(distance(*page)));
    let mut out = Vec::new();
    for (page, bytes) in candidates {
        if total <= budget {
            break;
        }
        total -= bytes;
        out.push(page);
    }
    out
}

pub fn zoom_step(current: usize, inward: bool) -> usize {
    if inward {
        (current + 1).min(ZOOM.len() - 1)
    } else {
        current.saturating_sub(1)
    }
}

fn to_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    let frames: SmallVec<[image::Frame; 1]> = SmallVec::from_elem(image::Frame::new(buffer), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

impl PdfDoc {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            sizes: None,
            zoom: DEFAULT_ZOOM,
            fit: 1.0,
            dpr: 2.0,
            pages: ListState::new(0, ListAlignment::Top, px(MARGIN)),
            rail: ListState::new(0, ListAlignment::Top, px(THUMB_MARGIN)),
            painted: HashMap::new(),
            failed: HashSet::new(),
            inflight: HashMap::new(),
            asked: HashMap::new(),
            next_id: 0,
            current: 0,
        }
    }

    pub fn opened(&mut self, sizes: Vec<(f32, f32)>) {
        let count = sizes.len();
        self.sizes = Some(Rc::new(sizes));
        self.pages = ListState::new(count, ListAlignment::Top, px(MARGIN));
        self.rail = ListState::new(count, ListAlignment::Top, px(THUMB_MARGIN));
    }

    pub fn is_open(&self) -> bool {
        self.sizes.is_some()
    }

    pub fn count(&self) -> usize {
        self.sizes.as_ref().map_or(0, |s| s.len())
    }

    pub fn has_rail(&self) -> bool {
        self.count() > 1
    }

    pub fn zoom(&self) -> usize {
        self.zoom
    }

    fn scale(&self) -> f32 {
        self.fit * ZOOM[self.zoom]
    }

    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        self.painted.drain().map(|(_, p)| p.image).collect()
    }

    pub fn set_zoom(&mut self, zoom: usize) {
        let zoom = zoom.min(ZOOM.len() - 1);
        if zoom == self.zoom {
            return;
        }
        self.zoom = zoom;
        self.pages.remeasure();
        self.pages.scroll_to(ListOffset {
            item_ix: self.current,
            offset_in_item: px(0.0),
        });
    }

    pub fn go_to(&mut self, page: usize) {
        if page >= self.count() {
            return;
        }
        self.current = page;
        self.pages.scroll_to(ListOffset {
            item_ix: page,
            offset_in_item: px(0.0),
        });
        self.rail.scroll_to_reveal_item(page);
    }

    pub fn scroll_pages(&mut self, distance: f32) {
        self.pages.scroll_by(px(distance));
    }

    pub fn layout(&mut self, column: f32, dpr: f32) {
        self.dpr = dpr.max(1.0);
        let Some(sizes) = self.sizes.as_ref() else {
            return;
        };
        let fit = fit_for(sizes[0].0, column);
        if (fit - self.fit).abs() > self.fit * 0.005 {
            self.fit = fit;
            self.pages.remeasure();
        }
    }

    fn ask(&mut self, kind: Kind, page: u32, scale: f32) {
        let key = (kind, page);
        if self.failed.contains(&key) {
            return;
        }
        if let Some(painted) = self.painted.get(&key)
            && !stale(painted.scale, scale)
        {
            return;
        }
        if let Some(id) = self.asked.get(&key)
            && let Some((_, _, asked)) = self.inflight.get(id)
        {
            if !stale(*asked, scale) {
                return;
            }
            let id = *id;
            self.inflight.remove(&id);
            self.session.cancel(id);
        }
        self.next_id += 1;
        let id = self.next_id;
        self.inflight.insert(id, (kind, page, scale));
        self.asked.insert(key, id);
        self.session.render(id, page, scale);
    }

    fn release_outside(&mut self, kind: Kind, keep: &Range<usize>) {
        let gone: Vec<u64> = self
            .inflight
            .iter()
            .filter(|(_, (k, page, _))| *k == kind && !keep.contains(&(*page as usize)))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some((kind, page, _)) = self.inflight.remove(&id) {
                self.asked.remove(&(kind, page));
                self.session.cancel(id);
            }
        }
    }

    fn evict(&mut self, kind: Kind, keep: &Range<usize>, budget: usize) -> Vec<Arc<RenderImage>> {
        let entries: Vec<(u32, usize)> = self
            .painted
            .iter()
            .filter(|((k, _), _)| *k == kind)
            .map(|((_, page), p)| (*page, p.bytes))
            .collect();
        evictions(&entries, keep, budget)
            .into_iter()
            .filter_map(|page| self.painted.remove(&(kind, page)).map(|p| p.image))
            .collect()
    }

    pub fn sync(&mut self, viewport: f32, rail_viewport: f32) -> Vec<Arc<RenderImage>> {
        let Some(sizes) = self.sizes.clone() else {
            return Vec::new();
        };
        let count = sizes.len();
        let scale = self.scale();
        let extent = |i: usize| page_extent(i, count, sizes[i].1, scale);
        let top = self.pages.logical_scroll_top();
        let offset = thelemail_ui::zoom::unzoom(top.offset_in_item);
        self.current = current_page(extent, count, top.item_ix, offset, viewport);
        let keep = wanted(extent, count, top.item_ix, offset, viewport, MARGIN);
        self.release_outside(Kind::Page, &keep);
        let mut order: Vec<usize> = keep.clone().collect();
        order.sort_by_key(|i| i.abs_diff(self.current));
        for i in order.into_iter().rev() {
            self.ask(Kind::Page, i as u32, scale * self.dpr);
        }
        let mut retired = self.evict(Kind::Page, &keep, PAGE_BUDGET);

        if count > 1 {
            let rail_top = self.rail.logical_scroll_top();
            let thumbs = wanted(
                |i| thumb_extent(i, sizes[i].0, sizes[i].1),
                count,
                rail_top.item_ix,
                thelemail_ui::zoom::unzoom(rail_top.offset_in_item),
                rail_viewport,
                THUMB_MARGIN,
            );
            self.release_outside(Kind::Thumb, &thumbs);
            for i in thumbs.clone().rev() {
                let thumb_scale = THUMB / sizes[i].0.max(1.0) * self.dpr;
                self.ask(Kind::Thumb, i as u32, thumb_scale);
            }
            retired.extend(self.evict(Kind::Thumb, &thumbs, THUMB_BUDGET));
        }
        retired
    }

    pub fn deliver(
        &mut self,
        id: u64,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    ) -> Option<Option<Arc<RenderImage>>> {
        let (kind, page, scale) = self.inflight.remove(&id)?;
        if self.asked.get(&(kind, page)) == Some(&id) {
            self.asked.remove(&(kind, page));
        }
        let bytes = bgra.len();
        let image = to_image(width, height, bgra)?;
        let old = self.painted.insert(
            (kind, page),
            Painted {
                image,
                scale,
                bytes,
            },
        );
        Some(old.map(|p| p.image))
    }

    pub fn fail(&mut self, id: u64) -> bool {
        let Some((kind, page, _)) = self.inflight.remove(&id) else {
            return false;
        };
        self.asked.remove(&(kind, page));
        self.failed.insert((kind, page));
        true
    }
}

fn eid(name: &'static str, key: &str) -> ElementId {
    ElementId::NamedChild(
        ElementId::Name(name.into()).into(),
        SharedString::from(key.to_owned()),
    )
}

pub fn render(doc: &PdfDoc, key: &str, theme: Theme, this: WeakEntity<Reader>) -> gpui_kit::Div {
    let c = |t| theme.color(t);
    let Some(sizes) = doc.sizes.clone() else {
        return div();
    };
    let count = sizes.len();
    let scale = doc.scale();
    let images: Rc<HashMap<(Kind, u32), Arc<RenderImage>>> = Rc::new(
        doc.painted
            .iter()
            .map(|(k, p)| (*k, p.image.clone()))
            .collect(),
    );
    let failed: Rc<HashSet<(Kind, u32)>> = Rc::new(doc.failed.clone());
    let page_bg = white();
    let failed_bg = c(ColorToken::BgRaised);
    let shadow = theme.shadow(ShadowToken::Md);

    let page_images = images.clone();
    let page_failed = failed.clone();
    let page_sizes = sizes.clone();
    let page_shadow = shadow.clone();
    let pages = list(doc.pages.clone(), move |i, _, _| {
        let (w, h) = page_sizes[i];
        let key = (Kind::Page, i as u32);
        let sheet = div()
            .flex_none()
            .w(px(w * scale))
            .h(px(h * scale))
            .bg(if page_failed.contains(&key) {
                failed_bg
            } else {
                page_bg
            })
            .shadow(page_shadow.clone())
            .when_some(page_images.get(&key).cloned(), |el, image| {
                el.child(img(ImageSource::Render(image)).size_full())
            });
        div()
            .w_full()
            .flex()
            .justify_center()
            .when(i == 0, |el| el.pt(px(TOP)))
            .pb(px(if i + 1 == count { BOTTOM } else { GAP }))
            .child(sheet)
            .into_any_element()
    })
    .size_full();

    let current = doc.current;
    let total = count as u64;
    let zoom = doc.zoom;
    let button = |id: &'static str, icon: IconName, label: SharedString| {
        Button::new(eid(id, key))
            .ghost()
            .size(Size::IconSm)
            .icon(icon)
            .tooltip(label.clone())
            .accessibility_label(label)
            .theme(theme)
    };
    let zoom_to = |inward: bool| {
        let this = this.clone();
        move |_: &gpui_kit::ClickEvent, _: &mut gpui_kit::Window, cx: &mut App| {
            this.update(cx, |r, cx| r.pdf_zoom(Some(inward), cx)).ok();
        }
    };
    let pill = div()
        .absolute()
        .bottom(px(16.0))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .px(px(6.0))
                .py(px(4.0))
                .rounded(px(RADIUS_PILL))
                .bg(c(ColorToken::BgRaised))
                .border_1()
                .border_color(c(ColorToken::Border))
                .shadow(shadow)
                .child(
                    button(
                        "pdf-zoom-out",
                        IconName::MagnifyingGlassMinus,
                        m::mail_preview_zoom_out().into(),
                    )
                    .disabled(zoom == 0)
                    .on_click(zoom_to(false)),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .font_family(FONT_MONO.name)
                        .text_size(px(11.5 * FONT_MONO.size_adjust))
                        .text_color(c(ColorToken::FgMuted))
                        .whitespace_nowrap()
                        .child(m::mail_preview_page(current as u64 + 1, total)),
                )
                .child(
                    button(
                        "pdf-zoom-in",
                        IconName::MagnifyingGlassPlus,
                        m::mail_preview_zoom_in().into(),
                    )
                    .disabled(zoom + 1 >= ZOOM.len())
                    .on_click(zoom_to(true)),
                ),
        );

    let column = div()
        .id(eid("pdf-pages", key))
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(c(ColorToken::BgSunken))
        .child(pages)
        .child(pill);

    let mut stage = div().flex_1().min_h_0().flex();
    if count > 1 {
        let rail_sizes = sizes.clone();
        let border = c(ColorToken::Border);
        let selected = c(ColorToken::Pine500);
        let muted = c(ColorToken::FgMuted);
        let strong = c(ColorToken::FgStrong);
        let raised = c(ColorToken::BgRaised);
        let key = key.to_owned();
        let rail = list(doc.rail.clone(), move |i, window, cx| {
            let (w, h) = rail_sizes[i];
            let thumb_key = (Kind::Thumb, i as u32);
            let on = i == current;
            let this = this.clone();
            let focus = keyed_focus(eid("pdf-thumb-focus", &format!("{key}-{i}")), window, cx);
            div()
                .id(eid("pdf-thumb", &format!("{key}-{i}")))
                .role(Role::Tab)
                .aria_label(m::mail_preview_page(i + 1, count))
                .aria_selected(on)
                .track_focus(&focus.tab_index(0))
                .focus_visible(move |s| s.bg(raised))
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(THUMB_SPACE))
                .when(i == 0, |el| el.pt(px(THUMB_TOP)))
                .pb(px(THUMB_GAP))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    this.update(cx, |r, cx| r.pdf_go_to(i, cx)).ok();
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(THUMB))
                        .h(px(thumb_height(w, h)))
                        .rounded(px(RADIUS_XS))
                        .overflow_hidden()
                        .bg(if failed.contains(&thumb_key) {
                            raised
                        } else {
                            page_bg
                        })
                        .border_2()
                        .border_color(if on { selected } else { border })
                        .when_some(images.get(&thumb_key).cloned(), |el, image| {
                            el.child(img(ImageSource::Render(image)).size_full())
                        }),
                )
                .child(
                    div()
                        .h(px(THUMB_LABEL))
                        .font_family(FONT_MONO.name)
                        .text_size(px(11.0 * FONT_MONO.size_adjust))
                        .when(on, |el| el.font_weight(FontWeight::SEMIBOLD))
                        .text_color(if on { strong } else { muted })
                        .child(SharedString::from((i + 1).to_string())),
                )
                .into_any_element()
        })
        .size_full();
        stage = stage.child(
            div()
                .flex_none()
                .w(px(RAIL))
                .h_full()
                .border_r_1()
                .border_color(c(ColorToken::Border))
                .bg(c(ColorToken::BgSunken))
                .child(rail),
        );
    }
    stage.child(column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_uses_the_first_page_and_caps_at_two() {
        assert_eq!(fit_for(612.0, 660.0), 1.0);
        assert_eq!(fit_for(100.0, 1000.0), MAX_FIT);
        assert!(fit_for(612.0, 0.0) > 0.0);
    }

    #[test]
    fn extents_include_the_first_and_last_padding() {
        assert_eq!(page_extent(0, 3, 100.0, 2.0), 200.0 + TOP + GAP);
        assert_eq!(page_extent(1, 3, 100.0, 2.0), 200.0 + GAP);
        assert_eq!(page_extent(2, 3, 100.0, 2.0), 200.0 + BOTTOM);
        assert_eq!(page_extent(0, 1, 100.0, 1.0), 100.0 + TOP + BOTTOM);
    }

    #[test]
    fn the_wanted_window_covers_the_viewport_and_its_margin() {
        let extent = |_| 1000.0;
        assert_eq!(wanted(extent, 50, 0, 0.0, 800.0, 800.0), 0..2);
        assert_eq!(wanted(extent, 50, 10, 500.0, 800.0, 800.0), 9..13);
        assert_eq!(wanted(extent, 50, 10, 0.0, 800.0, 800.0), 9..12);
        assert_eq!(wanted(extent, 3, 2, 0.0, 800.0, 800.0), 1..3);
        assert_eq!(wanted(extent, 0, 0, 0.0, 800.0, 800.0), 0..0);
        assert_eq!(wanted(|_| 10.0, 5, 0, 0.0, 800.0, 800.0), 0..5);
    }

    #[test]
    fn the_current_page_is_the_one_crossing_the_upper_third() {
        let extent = |_| 900.0;
        assert_eq!(current_page(extent, 10, 0, 0.0, 900.0), 0);
        assert_eq!(current_page(extent, 10, 0, 650.0, 900.0), 1);
        assert_eq!(current_page(extent, 10, 4, 100.0, 900.0), 4);
        assert_eq!(current_page(extent, 10, 9, 800.0, 900.0), 9);
        assert_eq!(current_page(extent, 0, 0, 0.0, 900.0), 0);
    }

    #[test]
    fn small_scale_changes_keep_the_painted_bitmap() {
        assert!(!stale(2.0, 2.01));
        assert!(stale(2.0, 2.5));
        assert!(stale(2.0, 1.0));
    }

    #[test]
    fn eviction_drops_the_farthest_pages_until_under_budget() {
        let entries = [(0, 10), (1, 10), (5, 10), (6, 10), (20, 10)];
        assert_eq!(evictions(&entries, &(5..7), 100), Vec::<u32>::new());
        assert_eq!(evictions(&entries, &(5..7), 30), vec![20, 0]);
        assert_eq!(evictions(&entries, &(0..2), 25), vec![20, 6, 5]);
        assert_eq!(evictions(&entries, &(0..30), 10), Vec::<u32>::new());
    }

    #[test]
    fn zoom_steps_stop_at_the_ends() {
        assert_eq!(zoom_step(DEFAULT_ZOOM, true), 3);
        assert_eq!(zoom_step(0, false), 0);
        assert_eq!(zoom_step(ZOOM.len() - 1, true), ZOOM.len() - 1);
    }
}
