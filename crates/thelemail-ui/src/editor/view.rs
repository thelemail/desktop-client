use crate::zoom::px;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::base::text::TextViewStyle;
use gpui_kit::base::text::editor_host::{
    BlockNode, Caret, CaretAffinity, FlowPosition, LeafGeometry, RenderContext,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, ClipboardItem, Context, Edges, EventEmitter, FocusHandle, Focusable,
    Global, Hsla, ImageSource, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Point, Render, Role, ScrollHandle, SharedString, Size, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, point, rems,
};
use thelemail_editor::clipboard::{nodes_from_html, to_html, to_text};
use thelemail_editor::{
    Direction, Doc, Editor, ListKind, MarkKind, Node, Point as TextPoint, Selection, Unit,
};
use thelemail_i18n::m;

use super::a11y::TextRuns;
use super::blocks::{IMAGE_SCHEME, block};
use super::element::EditorElement;
use super::flow::{self, Extent, Slot};
use super::picture;
use super::spell::{Spell, segments};
use super::*;
use crate::overlay::{ContextMenu, MenuEntry, MenuItem};
use crate::text::TextTokens as _;
use crate::theme::{ActiveTokens as _, Theme};
use crate::tokens::{ColorToken, FONT_SANS};

const BLINK: Duration = Duration::from_millis(530);
const TEXT_SIZE: f32 = 14.5;
const LINE_HEIGHT: f32 = 24.0;
const PARAGRAPH_GAP: f32 = 12.0;
const PAD: f32 = 16.0;

pub type ImageResolver = Arc<dyn Fn(&str) -> Option<ImageSource> + Send + Sync>;

#[derive(Clone, Copy)]
struct TextInputReset(fn());

impl Global for TextInputReset {}

pub fn set_text_input_reset(cx: &mut App, reset: fn()) {
    cx.set_global(TextInputReset(reset));
}

pub trait RichClipboard: 'static {
    fn write(&self, html: &str, text: &str) -> bool;
    fn read_html(&self) -> Option<String>;
}

struct ClipboardGlobal(Rc<dyn RichClipboard>);

impl Global for ClipboardGlobal {}

pub fn set_rich_clipboard(cx: &mut App, clipboard: impl RichClipboard) {
    cx.set_global(ClipboardGlobal(Rc::new(clipboard)));
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    Changed,
    LinkRequested(Option<SharedString>),
    Pasted(super::paste::Pasted),
    PastedMarkup {
        html: Option<SharedString>,
        text: SharedString,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragUnit {
    Grapheme,
    Word,
    Paragraph,
}

#[derive(Clone, Copy)]
struct Drag {
    unit: DragUnit,
    origin: Selection,
}

struct Row {
    node: Node,
    block: BlockNode,
    height: Pixels,
    known: bool,
    steady: bool,
}

impl Row {
    fn new(node: &Node) -> Self {
        Self {
            node: node.clone(),
            block: block(node, &mut |_| None),
            height: px(LINE_HEIGHT),
            known: false,
            steady: !has_images(node),
        }
    }

    fn extent(&self) -> Extent {
        Extent {
            height: self.height,
            known: self.known && self.steady,
        }
    }
}

fn has_images(node: &Node) -> bool {
    match node {
        Node::Para(para) => !para.content.images().is_empty(),
        Node::Container(container) => container.children.iter().any(has_images),
    }
}

pub(super) struct Reveal {
    pub(super) row: usize,
    pub(super) shown_in: Option<Size<Pixels>>,
}

pub(super) struct Item {
    key: u64,
    block: BlockNode,
    flow: FlowPosition,
    context: RenderContext,
}

impl Item {
    pub(super) fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        self.block.render_with_id(
            ("rich-block", self.key),
            self.flow,
            &self.context,
            window,
            cx,
        )
    }
}

pub struct RichEditor {
    pub(super) editor: Editor,
    pub(super) focus: FocusHandle,
    rows: Vec<Row>,
    scroll: Option<ScrollHandle>,
    top: Pixels,
    measured_at: (Pixels, f32),
    pub(super) geometry: HashMap<u64, LeafGeometry>,
    pub(super) viewport: Bounds<Pixels>,
    content_right: Pixels,
    shown_in: Option<Size<Pixels>>,
    pub(super) affinity: CaretAffinity,
    pub(super) caret_visible: bool,
    pub(super) reveal: bool,
    goal_x: Option<Pixels>,
    drag: Option<Drag>,
    blink: Option<Task<()>>,
    image_source: Option<ImageResolver>,
    pub(super) system_composing: bool,
    label: SharedString,
    placeholder: SharedString,
    context: Option<RenderContext>,
    seen_doc: u64,
    accepts_attachments: bool,
    pub(super) read_only: bool,
    intercept_paste: bool,
    pub(super) frame_work: Duration,
    pub(super) spell: Spell,
}

impl EventEmitter<EditorEvent> for RichEditor {}

impl Focusable for RichEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn same(a: &Node, b: &Node) -> bool {
    match (a, b) {
        (Node::Para(a), Node::Para(b)) => Arc::ptr_eq(a, b),
        (Node::Container(a), Node::Container(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

impl RichEditor {
    pub fn new(doc: Doc, cx: &mut Context<Self>) -> Self {
        let editor = Editor::new(doc);
        let rows = editor.doc().children().iter().map(Row::new).collect();
        let mut this = Self {
            editor,
            focus: cx.focus_handle().tab_stop(true),
            rows,
            scroll: None,
            top: Pixels::ZERO,
            measured_at: (Pixels::ZERO, 0.),
            geometry: HashMap::new(),
            viewport: Bounds::default(),
            content_right: Pixels::ZERO,
            shown_in: None,
            affinity: CaretAffinity::Downstream,
            caret_visible: true,
            reveal: false,
            goal_x: None,
            drag: None,
            blink: None,
            image_source: None,
            system_composing: false,
            label: SharedString::default(),
            placeholder: SharedString::default(),
            context: None,
            seen_doc: 0,
            accepts_attachments: false,
            read_only: false,
            intercept_paste: false,
            frame_work: Duration::ZERO,
            spell: Spell::default(),
        };
        this.schedule_spell(cx);
        this
    }

    pub fn frame_work(&self) -> Duration {
        self.frame_work
    }

    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    pub fn set_doc(&mut self, doc: Doc, cx: &mut Context<Self>) {
        self.editor.set_doc(doc);
        self.changed(cx);
    }

    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    pub fn set_html(&mut self, html: &str, cx: &mut Context<Self>) {
        self.editor.set_html(html);
        self.changed(cx);
    }

    pub fn request_link(&mut self, cx: &mut Context<Self>) {
        let current = self
            .editor
            .current_link()
            .map(|link| SharedString::from(link.to_string()));
        cx.emit(EditorEvent::LinkRequested(current));
    }

    pub fn set_accepts_attachments(&mut self, accepts: bool) {
        self.accepts_attachments = accepts;
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub fn set_intercept_paste(&mut self, intercept: bool) {
        self.intercept_paste = intercept;
    }

    pub fn paste_plain_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.edit(cx, |editor| editor.paste_text(text));
    }

    pub fn paste_html(&mut self, html: &str, cx: &mut Context<Self>) {
        let nodes = nodes_from_html(html);
        if !nodes.is_empty() {
            self.edit(cx, |editor| editor.paste_nodes(&nodes));
        }
    }

    pub fn set_image_source(&mut self, resolver: ImageResolver) {
        self.image_source = Some(resolver);
        self.rows = self.rows.iter().map(|row| Row::new(&row.node)).collect();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    fn sync(&mut self) {
        let next = self.editor.doc().children();
        let kept = |(a, b): (&Node, &Row)| same(a, &b.node);
        if next.len() == self.rows.len() && next.iter().zip(&self.rows).all(kept) {
            return;
        }
        let prefix = next
            .iter()
            .zip(&self.rows)
            .take_while(|(a, b)| same(a, &b.node))
            .count();
        let max_suffix = next.len().min(self.rows.len()) - prefix;
        let suffix = next
            .iter()
            .rev()
            .zip(self.rows.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| same(a, &b.node))
            .count();
        let old = prefix..self.rows.len() - suffix;
        let new = prefix..next.len() - suffix;
        let mut fresh: Vec<Row> = next[new.clone()].iter().map(Row::new).collect();
        for (row, was) in fresh.iter_mut().zip(&self.rows[old.clone()]) {
            row.height = was.height;
        }
        self.rows.splice(old, fresh);
        for ix in [new.start.checked_sub(1), Some(new.end)]
            .into_iter()
            .flatten()
        {
            if let Some(row) = self.rows.get_mut(ix) {
                row.known = false;
            }
        }
    }

    fn end_stray_composition(&mut self, window: &Window, cx: &mut App) {
        if self.editor.is_composing() && !self.focus.is_focused(window) {
            self.editor.unmark();
        }
        if self.system_composing && !self.editor.is_composing() {
            self.system_composing = false;
            if let Some(reset) = cx.try_global::<TextInputReset>().copied() {
                cx.defer(move |_| (reset.0)());
            }
        }
    }

    fn loading_size(&self, key: &str, window: &mut Window, cx: &mut App) -> Option<Size<Pixels>> {
        let ImageSource::Image(image) = self.image_source.as_ref()?(key)? else {
            return None;
        };
        let room = self.measured_at.0 - px(PAD) * 2.;
        if room <= Pixels::ZERO || image.clone().get_render_image(window, cx).is_some() {
            return None;
        }
        Some(picture::fitted(picture::natural(&image.bytes)?, room))
    }

    pub(super) fn item(&self, ix: usize, window: &mut Window, cx: &mut App) -> Option<Item> {
        let row = self.rows.get(ix)?;
        let is_last = ix + 1 == self.rows.len();
        let flow = match ix.checked_sub(1).and_then(|prev| self.rows.get(prev)) {
            Some(prev) => FlowPosition::at(&[&prev.block, &row.block], 1, is_last),
            None => FlowPosition::at(&[&row.block], 0, is_last),
        };
        Some(Item {
            key: row.node.key(),
            block: if row.steady {
                row.block.clone()
            } else {
                block(&row.node, &mut |key| self.loading_size(key, window, cx))
            },
            flow,
            context: self.context.clone()?,
        })
    }

    pub(super) fn begin_frame(
        &mut self,
        scroll: Option<ScrollHandle>,
        focused: bool,
    ) -> (Vec<Slot>, Option<Reveal>) {
        self.scroll = scroll;
        let factor = crate::zoom::factor();
        if self.measured_at.1 != factor {
            self.measured_at.1 = factor;
            self.forget_heights();
        }
        let head = self.editor.selection().head;
        let caret = self
            .editor
            .outline()
            .by_key(head.key)
            .and_then(|leaf| leaf.path.first().copied());
        let reveal = std::mem::take(&mut self.reveal) && focused;
        let target = caret.filter(|_| focused).map(|row| Reveal {
            row,
            shown_in: match reveal {
                true => None,
                false => self.shown_in,
            },
        });
        let target = target.filter(|target| reveal || target.shown_in.is_some());
        let extents: Vec<Extent> = self.rows.iter().map(Row::extent).collect();
        let Some(view) = self
            .scroll
            .as_ref()
            .map(|handle| (handle.offset().y, handle.bounds().size.height))
            .filter(|(_, height)| *height > Pixels::ZERO)
        else {
            return ((0..self.rows.len()).map(Slot::Row).collect(), target);
        };
        let (offset, height) = view;
        let mut near = vec![flow::window(&extents, -offset - self.top, self.top, height)];
        if reveal && let Some(ix) = caret {
            let top = flow::top_of(&extents, ix);
            let bottom = top + extents.get(ix).map_or(Pixels::ZERO, |row| row.height);
            near.push(top - height * 2.0..bottom + height * 2.0);
        }
        (flow::slots(&extents, caret, &near), target)
    }

    pub(super) fn end_frame(
        &mut self,
        geometry: HashMap<u64, LeafGeometry>,
        bounds: Bounds<Pixels>,
        padding: Edges<Pixels>,
        heights: &[(usize, Pixels)],
    ) -> bool {
        self.geometry = geometry;
        self.viewport = bounds;
        self.content_right = bounds.right() - padding.right;
        self.top = self.scroll.as_ref().map_or(Pixels::ZERO, |handle| {
            bounds.top() + padding.top - handle.bounds().top() - handle.offset().y
        });
        let view = self.scroll.as_ref().map(ScrollHandle::bounds);
        self.shown_in = view.zip(self.caret_rect()).and_then(|(view, caret)| {
            flow::within(view.top()..view.bottom(), caret.top()..caret.bottom())
                .then_some(view.size)
        });
        let settled = self.measured_at.0 == bounds.size.width || heights.len() == self.rows.len();
        if self.measured_at.0 != bounds.size.width {
            self.measured_at.0 = bounds.size.width;
            self.forget_heights();
        }
        for (ix, height) in heights {
            if let Some(row) = self.rows.get_mut(*ix) {
                row.height = *height;
                row.known = true;
            }
        }
        settled
    }

    fn forget_heights(&mut self) {
        for row in &mut self.rows {
            row.known = false;
        }
    }

    fn context(&self, theme: &Theme) -> RenderContext {
        let style = TextViewStyle::default()
            .with_foreground(theme.color(ColorToken::Fg))
            .with_muted_foreground(theme.color(ColorToken::Fg))
            .with_link(theme.color(ColorToken::Link))
            .with_selection(theme.color(ColorToken::Selection))
            .with_border(theme.color(ColorToken::BorderStrong))
            .with_paragraph_gap(rems(PARAGRAPH_GAP / 16.0))
            .with_blockquote_style(
                gpui_kit::StyleRefinement::default()
                    .pl(px(12.))
                    .border_l(px(3.))
                    .border_color(theme.color(ColorToken::BorderStrong)),
            );
        let resolver = self.image_source.clone();
        RenderContext::new(style)
            .with_body_font_size(px(TEXT_SIZE * FONT_SANS.size_adjust))
            .on_link_click(|_, _, _, _| {})
            .with_image_source(move |uri| {
                let key = uri.as_ref().strip_prefix(IMAGE_SCHEME).unwrap_or_default();
                resolver
                    .as_ref()
                    .and_then(|resolve| resolve(key))
                    .unwrap_or_else(blank_image)
            })
    }

    pub(super) fn decorations(
        &self,
        theme: &Theme,
        shown: &HashSet<usize>,
    ) -> HashMap<u64, Vec<(std::ops::Range<usize>, Hsla)>> {
        let mut out: HashMap<u64, Vec<(std::ops::Range<usize>, Hsla)>> = HashMap::new();
        let (a, b) = self.editor.ordered();
        if a == b {
            return out;
        }
        let outline = self.editor.outline();
        let (Some(ia), Some(ib)) = (outline.index_of(a.key), outline.index_of(b.key)) else {
            return out;
        };
        let color = theme.color(ColorToken::Selection);
        for index in ia..=ib {
            let leaf = outline.leaf(index);
            if !leaf.path.first().is_some_and(|row| shown.contains(row)) {
                continue;
            }
            let from = if index == ia { a.offset } else { 0 };
            let to = if index == ib { b.offset } else { leaf.len() };
            out.entry(leaf.key()).or_default().push((from..to, color));
        }
        out
    }

    pub(super) fn caret_rect(&self) -> Option<Bounds<Pixels>> {
        let mut caret = self.caret_in(&self.geometry)?;
        caret.origin.x = caret.origin.x.min(self.content_right);
        Some(caret)
    }

    pub(super) fn caret_in(&self, geometry: &HashMap<u64, LeafGeometry>) -> Option<Bounds<Pixels>> {
        let head = self.editor.selection().head;
        let geometry = geometry.get(&head.key)?;
        let origin = geometry.position_for_caret(Caret {
            index: head.offset,
            affinity: self.affinity,
        });
        let line = geometry.line_height();
        let height = geometry.caret_height();
        Some(Bounds::new(
            point(origin.x, origin.y + (line - height) / 2.),
            gpui_kit::size(px(1.5), height),
        ))
    }

    pub(super) fn marked_lines(&self) -> Vec<(Point<Pixels>, Pixels)> {
        let Some((a, b)) = self.editor.marked_point_range() else {
            return Vec::new();
        };
        let (Some(geometry), Some(leaf)) = (
            self.geometry.get(&a.key),
            self.editor.outline().by_key(a.key),
        ) else {
            return Vec::new();
        };
        let line = geometry.line_height();
        segments(geometry, leaf.text(), a.offset..b.offset)
            .into_iter()
            .map(|(origin, width)| (point(origin.x, origin.y + line - px(3.)), width))
            .collect()
    }

    pub(super) fn hit(&self, position: Point<Pixels>) -> Option<(TextPoint, CaretAffinity)> {
        let distance = |bounds: &Bounds<Pixels>| {
            let dy = if position.y < bounds.top() {
                bounds.top() - position.y
            } else if position.y > bounds.bottom() {
                position.y - bounds.bottom()
            } else {
                px(0.)
            };
            let dx = if position.x < bounds.left() {
                bounds.left() - position.x
            } else if position.x > bounds.right() {
                position.x - bounds.right()
            } else {
                px(0.)
            };
            (dy, dx)
        };
        let (key, geometry) = self
            .geometry
            .iter()
            .filter(|(key, _)| self.editor.outline().index_of(**key).is_some())
            .min_by(|a, b| {
                distance(&a.1.bounds())
                    .partial_cmp(&distance(&b.1.bounds()))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })?;
        let caret = geometry.caret_for_position(position);
        let point = self
            .editor
            .outline()
            .clamp(TextPoint::new(*key, caret.index))?;
        Some((point, caret.affinity))
    }

    fn caret_origin(&self) -> Option<(Point<Pixels>, Pixels)> {
        let head = self.editor.selection().head;
        let geometry = self.geometry.get(&head.key)?;
        Some((
            geometry.position_for_caret(Caret {
                index: head.offset,
                affinity: self.affinity,
            }),
            geometry.line_height(),
        ))
    }

    fn vertical(&self, up: bool) -> Option<(TextPoint, CaretAffinity, Pixels)> {
        let (origin, line) = self.caret_origin()?;
        let x = self.goal_x.unwrap_or(origin.x);
        let y = if up {
            origin.y - px(2.)
        } else {
            origin.y + line + px(2.)
        };
        let outline = self.editor.outline();
        let leaves = self
            .geometry
            .iter()
            .filter(|(key, _)| outline.index_of(**key).is_some());
        let containing = leaves
            .clone()
            .find(|(_, g)| g.bounds().top() <= y && y < g.bounds().bottom());
        let (key, geometry, y) = match containing {
            Some((key, geometry)) => (key, geometry, y),
            None if up => {
                let (key, geometry) =
                    leaves
                        .filter(|(_, g)| g.bounds().bottom() <= y)
                        .max_by(|a, b| {
                            a.1.bounds()
                                .bottom()
                                .partial_cmp(&b.1.bounds().bottom())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })?;
                (key, geometry, geometry.bounds().bottom() - px(1.))
            }
            None => {
                let (key, geometry) =
                    leaves
                        .filter(|(_, g)| g.bounds().top() >= y)
                        .min_by(|a, b| {
                            a.1.bounds()
                                .top()
                                .partial_cmp(&b.1.bounds().top())
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })?;
                (key, geometry, geometry.bounds().top() + px(1.))
            }
        };
        let caret = geometry.caret_for_position(point(x, y));
        let target = outline.clamp(TextPoint::new(*key, caret.index))?;
        Some((target, caret.affinity, x))
    }

    fn line_edge(&self, end: bool) -> (TextPoint, CaretAffinity) {
        let head = self.editor.selection().head;
        if let (Some((origin, line)), Some(geometry)) =
            (self.caret_origin(), self.geometry.get(&head.key))
        {
            let bounds = geometry.bounds();
            let x = if end {
                bounds.right() + px(10_000.)
            } else {
                bounds.left() - px(10_000.)
            };
            let caret = geometry.caret_for_position(point(x, origin.y + line / 2.));
            let affinity = if end {
                CaretAffinity::Upstream
            } else {
                CaretAffinity::Downstream
            };
            if let Some(target) = self
                .editor
                .outline()
                .clamp(TextPoint::new(head.key, caret.index))
            {
                return (target, affinity);
            }
        }
        let text = self
            .editor
            .outline()
            .by_key(head.key)
            .map(|leaf| leaf.text().to_owned())
            .unwrap_or_default();
        let offset = if end {
            thelemail_editor::hard_line_end(&text, head.offset)
        } else {
            thelemail_editor::hard_line_start(&text, head.offset)
        };
        (TextPoint::new(head.key, offset), CaretAffinity::Downstream)
    }

    fn place(
        &mut self,
        head: TextPoint,
        affinity: CaretAffinity,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        let anchor = if extend {
            self.editor.selection().anchor
        } else {
            head
        };
        self.editor.set_selection(Selection::new(anchor, head));
        self.affinity = affinity;
        self.reveal = true;
        self.restart_blink(cx);
        cx.notify();
    }

    fn horizontal(&mut self, forward: bool, unit: Unit, extend: bool, cx: &mut Context<Self>) {
        self.goal_x = None;
        let selection = self.editor.selection();
        if !extend && !selection.is_caret() && unit == Unit::Grapheme {
            let (a, b) = self.editor.ordered();
            self.place(
                if forward { b } else { a },
                CaretAffinity::Downstream,
                false,
                cx,
            );
            return;
        }
        let head = selection.head;
        let target = if forward {
            self.editor.step_forward(head, unit)
        } else {
            self.editor.step_back(head, unit)
        };
        self.place(target, CaretAffinity::Downstream, extend, cx);
    }

    fn move_vertical(&mut self, up: bool, extend: bool, cx: &mut Context<Self>) {
        match self.vertical(up) {
            Some((target, affinity, x)) if target != self.editor.selection().head || extend => {
                self.place(target, affinity, extend, cx);
                self.goal_x = Some(x);
            }
            _ => {
                let outline = self.editor.outline();
                let head = self.editor.selection().head;
                let target = if up {
                    outline
                        .before(head)
                        .map(|p| TextPoint::new(p.key, 0))
                        .unwrap_or_else(|| outline.start())
                } else {
                    outline
                        .after(head)
                        .map(|p| {
                            let len = outline.by_key(p.key).map_or(0, |leaf| leaf.len());
                            TextPoint::new(p.key, len.min(head.offset))
                        })
                        .unwrap_or_else(|| outline.end())
                };
                let target = outline.clamp(target).unwrap_or(target);
                self.place(target, CaretAffinity::Downstream, extend, cx);
            }
        }
    }

    fn move_line(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.goal_x = None;
        let (target, affinity) = self.line_edge(end);
        self.place(target, affinity, extend, cx);
    }

    fn move_doc(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        self.goal_x = None;
        let outline = self.editor.outline();
        let target = if end { outline.end() } else { outline.start() };
        self.place(target, CaretAffinity::Downstream, extend, cx);
    }

    pub(super) fn changed(&mut self, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.affinity = CaretAffinity::Downstream;
        self.reveal = true;
        self.restart_blink(cx);
        if self.editor.doc_revision() != self.seen_doc {
            self.seen_doc = self.editor.doc_revision();
            cx.emit(EditorEvent::Changed);
            self.schedule_spell(cx);
        }
        cx.notify();
    }

    pub fn edit(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Editor)) {
        f(&mut self.editor);
        self.changed(cx);
    }

    pub(super) fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BLINK).await;
                let alive = this
                    .update(cx, |this, cx| {
                        this.caret_visible = !this.caret_visible;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
    }

    pub(super) fn mouse_down(
        &mut self,
        position: Point<Pixels>,
        clicks: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let Some((target, affinity)) = self.hit(position) else {
            return;
        };
        self.goal_x = None;
        let unit = match clicks {
            0 | 1 => DragUnit::Grapheme,
            2 => DragUnit::Word,
            _ => DragUnit::Paragraph,
        };
        let selection = match unit {
            DragUnit::Grapheme if shift => Selection::new(self.editor.selection().anchor, target),
            DragUnit::Grapheme => Selection::caret(target),
            DragUnit::Word => self.editor.word_range(target),
            DragUnit::Paragraph => self.editor.para_range(target),
        };
        self.drag = Some(Drag {
            unit,
            origin: selection,
        });
        self.editor.set_selection(selection);
        self.affinity = affinity;
        self.restart_blink(cx);
        cx.notify();
    }

    pub(super) fn context_click(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.drag = None;
        let Some((target, affinity)) = self.hit(position) else {
            self.spell.target = None;
            return;
        };
        let (a, b) = self.editor.ordered();
        let outline = self.editor.outline();
        let inside = a != b && outline.cmp(a, target).is_le() && outline.cmp(target, b).is_le();
        if !inside {
            self.editor.set_selection(Selection::caret(target));
            self.affinity = affinity;
        }
        self.spell_target_at(target.key, target.offset);
        self.restart_blink(cx);
        cx.notify();
    }

    fn menu_toggled(&mut self, open: bool, cx: &mut Context<Self>) {
        if !open {
            self.spell.target = None;
        } else if self.spell.target.is_none() {
            let head = self.editor.selection().head;
            self.spell_target_at(head.key, head.offset);
        }
        cx.notify();
    }

    fn menu_entries(&self, cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let this = cx.entity().downgrade();
        let act = move |f: fn(&mut RichEditor, &mut Context<RichEditor>)| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, f).ok();
            }
        };
        let mut entries = Vec::new();
        if let Some((_, item)) = &self.spell.target {
            if item.suggestions.is_empty() {
                entries.push(
                    MenuItem::new(m::desktop_spell_no_guesses())
                        .disabled(true)
                        .into(),
                );
            }
            for suggestion in &item.suggestions {
                let this = cx.entity().downgrade();
                let word = suggestion.clone();
                entries.push(
                    MenuItem::new(suggestion.clone())
                        .on_select(move |_, cx| {
                            this.update(cx, |editor, cx| editor.replace_misspelling(&word, cx))
                                .ok();
                        })
                        .into(),
                );
            }
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuItem::new(m::desktop_spell_learn())
                    .on_select(act(RichEditor::learn_misspelling))
                    .into(),
            );
            entries.push(
                MenuItem::new(m::desktop_spell_ignore())
                    .on_select(act(RichEditor::ignore_misspelling))
                    .into(),
            );
            entries.push(MenuEntry::Separator);
        }
        let selected = !self.editor.selection().is_caret();
        entries.push(
            MenuItem::new(m::desktop_menu_cut())
                .disabled(!selected)
                .on_select(act(|editor, cx| {
                    if editor.copy_selection(cx) {
                        editor.edit(cx, |e| e.delete(Direction::Backward, Unit::Grapheme));
                    }
                }))
                .into(),
        );
        entries.push(
            MenuItem::new(m::desktop_menu_copy())
                .disabled(!selected)
                .on_select(act(|editor, cx| {
                    editor.copy_selection(cx);
                }))
                .into(),
        );
        entries.push(
            MenuItem::new(m::desktop_menu_paste())
                .on_select(act(RichEditor::paste_rich))
                .into(),
        );
        entries
    }

    pub(super) fn mouse_drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        if let Some(scroll) = &self.scroll {
            let view = scroll.bounds();
            let past = if position.y < view.top() {
                position.y - view.top()
            } else {
                (position.y - view.bottom()).max(Pixels::ZERO)
            };
            if past != Pixels::ZERO {
                let offset = scroll.offset();
                let y = (offset.y - past).clamp(-scroll.max_offset().y, Pixels::ZERO);
                scroll.set_offset(point(offset.x, y));
            }
        }
        let Some((target, affinity)) = self.hit(position) else {
            return;
        };
        let outline = self.editor.outline();
        let selection = match drag.unit {
            DragUnit::Grapheme => Selection::new(drag.origin.anchor, target),
            DragUnit::Word | DragUnit::Paragraph => {
                let around = if drag.unit == DragUnit::Word {
                    self.editor.word_range(target)
                } else {
                    self.editor.para_range(target)
                };
                let (start, end) = outline.ordered(drag.origin.anchor, drag.origin.head);
                if outline.cmp(target, start).is_lt() {
                    Selection::new(end, around.anchor)
                } else {
                    Selection::new(start, around.head)
                }
            }
        };
        self.editor.set_selection(selection);
        self.affinity = affinity;
        self.reveal = false;
        cx.notify();
    }

    pub(super) fn mouse_up(&mut self) {
        self.drag = None;
    }

    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn copy_selection(&self, cx: &mut App) -> bool {
        let nodes = self.editor.selected_nodes();
        if nodes.is_empty() {
            return false;
        }
        let html = to_html(&nodes);
        let text = to_text(&nodes);
        let written = cx
            .try_global::<ClipboardGlobal>()
            .map(|clipboard| clipboard.0.clone())
            .is_some_and(|clipboard| clipboard.write(&html, &text));
        if !written {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        true
    }

    fn paste_rich(&mut self, cx: &mut Context<Self>) {
        if self.accepts_attachments
            && let Some(pasted) = cx
                .read_from_clipboard()
                .as_ref()
                .and_then(super::paste::pasted)
        {
            cx.emit(EditorEvent::Pasted(pasted));
            return;
        }
        let html = cx
            .try_global::<ClipboardGlobal>()
            .map(|clipboard| clipboard.0.clone())
            .and_then(|clipboard| clipboard.read_html());
        if self.intercept_paste {
            let text = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            if html.is_some() || !text.is_empty() {
                cx.emit(EditorEvent::PastedMarkup {
                    html: html.map(SharedString::from),
                    text: text.into(),
                });
            }
            return;
        }
        if let Some(html) = html {
            let nodes = nodes_from_html(&html);
            if !nodes.is_empty() {
                self.edit(cx, |editor| editor.paste_nodes(&nodes));
                return;
            }
        }
        self.paste_plain(cx);
    }

    fn paste_plain(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        self.edit(cx, |editor| editor.paste_text(&text));
    }

    fn actions(
        &self,
        root: gpui_kit::Stateful<gpui_kit::Div>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        root.on_action(cx.listener(|this, _: &Backspace, _, cx| {
            this.edit(cx, |e| e.delete(Direction::Backward, Unit::Grapheme))
        }))
        .on_action(cx.listener(|this, _: &DeleteForward, _, cx| {
            this.edit(cx, |e| e.delete(Direction::Forward, Unit::Grapheme))
        }))
        .on_action(cx.listener(|this, _: &DeleteWordBackward, _, cx| {
            this.edit(cx, |e| e.delete(Direction::Backward, Unit::Word))
        }))
        .on_action(cx.listener(|this, _: &DeleteWordForward, _, cx| {
            this.edit(cx, |e| e.delete(Direction::Forward, Unit::Word))
        }))
        .on_action(
            cx.listener(|this, _: &DeleteLineBackward, _, cx| this.delete_to_line_edge(false, cx)),
        )
        .on_action(
            cx.listener(|this, _: &DeleteLineForward, _, cx| this.delete_to_line_edge(true, cx)),
        )
        .on_action(cx.listener(|this, _: &Newline, _, cx| this.edit(cx, Editor::split_block)))
        .on_action(cx.listener(|this, _: &LineBreak, _, cx| this.edit(cx, Editor::insert_break)))
        .on_action(cx.listener(|this, _: &MoveLeft, _, cx| {
            this.horizontal(false, Unit::Grapheme, false, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveRight, _, cx| {
            this.horizontal(true, Unit::Grapheme, false, cx)
        }))
        .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
            this.horizontal(false, Unit::Grapheme, true, cx)
        }))
        .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
            this.horizontal(true, Unit::Grapheme, true, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveWordLeft, _, cx| {
            this.horizontal(false, Unit::Word, false, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveWordRight, _, cx| {
            this.horizontal(true, Unit::Word, false, cx)
        }))
        .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| {
            this.horizontal(false, Unit::Word, true, cx)
        }))
        .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| {
            this.horizontal(true, Unit::Word, true, cx)
        }))
        .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_vertical(true, false, cx)))
        .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_vertical(false, false, cx)))
        .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.move_vertical(true, true, cx)))
        .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.move_vertical(false, true, cx)))
        .on_action(cx.listener(|this, _: &MoveLineStart, _, cx| this.move_line(false, false, cx)))
        .on_action(cx.listener(|this, _: &MoveLineEnd, _, cx| this.move_line(true, false, cx)))
        .on_action(cx.listener(|this, _: &SelectLineStart, _, cx| this.move_line(false, true, cx)))
        .on_action(cx.listener(|this, _: &SelectLineEnd, _, cx| this.move_line(true, true, cx)))
        .on_action(cx.listener(|this, _: &MoveDocStart, _, cx| this.move_doc(false, false, cx)))
        .on_action(cx.listener(|this, _: &MoveDocEnd, _, cx| this.move_doc(true, false, cx)))
        .on_action(cx.listener(|this, _: &SelectDocStart, _, cx| this.move_doc(false, true, cx)))
        .on_action(cx.listener(|this, _: &SelectDocEnd, _, cx| this.move_doc(true, true, cx)))
        .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
            this.editor.select_all();
            this.restart_blink(cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Copy, _, cx| {
            this.copy_selection(cx);
        }))
        .on_action(cx.listener(|this, _: &Cut, _, cx| {
            if this.copy_selection(cx) {
                this.edit(cx, |e| e.delete(Direction::Backward, Unit::Grapheme));
            }
        }))
        .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste_rich(cx)))
        .on_action(cx.listener(|this, _: &PastePlain, _, cx| this.paste_plain(cx)))
        .on_action(cx.listener(|this, _: &ToggleBold, _, cx| {
            this.edit(cx, |e| e.toggle_mark(MarkKind::Bold))
        }))
        .on_action(cx.listener(|this, _: &ToggleItalic, _, cx| {
            this.edit(cx, |e| e.toggle_mark(MarkKind::Italic))
        }))
        .on_action(cx.listener(|this, _: &ToggleUnderline, _, cx| {
            this.edit(cx, |e| e.toggle_mark(MarkKind::Underline))
        }))
        .on_action(cx.listener(|this, _: &ToggleBulletList, _, cx| {
            this.edit(cx, |e| {
                e.toggle_list(ListKind::Bullet);
            })
        }))
        .on_action(cx.listener(|this, _: &ToggleOrderedList, _, cx| {
            this.edit(cx, |e| {
                e.toggle_list(ListKind::Ordered);
            })
        }))
        .on_action(cx.listener(|this, _: &ToggleQuote, _, cx| {
            this.edit(cx, |e| {
                e.toggle_quote();
            })
        }))
        .on_action(cx.listener(|this, _: &EditLink, _, cx| this.request_link(cx)))
        .on_action(cx.listener(|this, _: &Indent, _, cx| {
            if this.editor.sink_item() {
                this.changed(cx);
            } else {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &Outdent, _, cx| {
            if this.editor.lift_item() {
                this.changed(cx);
            } else {
                cx.propagate();
            }
        }))
        .on_action(cx.listener(|this, _: &Undo, _, cx| {
            this.edit(cx, |e| {
                e.undo();
            })
        }))
        .on_action(cx.listener(|this, _: &Redo, _, cx| {
            this.edit(cx, |e| {
                e.redo();
            })
        }))
    }

    fn delete_to_line_edge(&mut self, end: bool, cx: &mut Context<Self>) {
        if !self.editor.selection().is_caret() {
            self.edit(cx, |e| e.delete(Direction::Backward, Unit::Grapheme));
            return;
        }
        let head = self.editor.selection().head;
        let (edge, _) = self.line_edge(end);
        if edge == head {
            let unit = Unit::Grapheme;
            let direction = if end {
                Direction::Forward
            } else {
                Direction::Backward
            };
            self.edit(cx, |e| e.delete(direction, unit));
        } else {
            self.edit(cx, |e| e.delete_range(head, edge));
        }
    }
}

fn blank_image() -> ImageSource {
    static PIXEL: std::sync::LazyLock<Arc<gpui_kit::Image>> = std::sync::LazyLock::new(|| {
        Arc::new(gpui_kit::Image::from_bytes(
            gpui_kit::ImageFormat::Png,
            vec![
                0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9c, 0x63, 0x60, 0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f,
                0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
            ],
        ))
    });
    ImageSource::Image(PIXEL.clone())
}

impl Render for RichEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync();
        self.end_stray_composition(window, cx);
        let theme = *cx.tokens();
        self.context = Some(self.context(&theme));
        let runs = window
            .is_a11y_active()
            .then(|| TextRuns::capture(self.editor.outline(), self.editor.selection()))
            .flatten();
        let value = window
            .is_a11y_active()
            .then(|| self.editor.outline().text16(0..self.editor.len16()));
        let read_only = self.read_only;
        let root = div()
            .id("rich-editor")
            .when(!read_only, |el| {
                el.key_context(CONTEXT).track_focus(&self.focus)
            })
            .role(Role::MultilineTextInput)
            .when(!self.label.is_empty(), |el| {
                el.aria_label(self.label.clone())
            })
            .when_some(value, |el, value| el.aria_value(value))
            .when_some(runs, |el, runs| {
                el.a11y_synthetic_children(move |b| runs.push(b))
            })
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .flex_grow(1.0)
            .flex_shrink_0()
            .family(&FONT_SANS)
            .text_size(px(TEXT_SIZE * FONT_SANS.size_adjust))
            .line_height(px(LINE_HEIGHT))
            .text_color(theme.color(ColorToken::Fg));
        let placeholder = (!read_only
            && !self.placeholder.is_empty()
            && self.editor.is_empty()
            && !self.editor.is_composing())
        .then(|| self.placeholder.clone());
        let menu_id = SharedString::from(format!("rich-editor-menu-{}", cx.entity_id()));
        let entries = self.menu_entries(cx);
        let key_point = self.caret_rect().map(|caret| caret.bottom_left());
        let toggled = cx.entity().downgrade();
        let root = if read_only {
            root
        } else {
            self.actions(root, cx)
        };
        let body = root
            .child(EditorElement::new(cx.entity(), Edges::all(px(PAD))))
            .when_some(placeholder, |el, text| {
                el.child(
                    div()
                        .absolute()
                        .top(px(PAD))
                        .left(px(PAD))
                        .right(px(PAD))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(text),
                )
            });
        if read_only {
            return body.into_any_element();
        }
        ContextMenu::new(menu_id, body)
            .fill()
            .theme(theme)
            .entries(entries)
            .key_point(key_point)
            .on_toggle(move |open, _, cx| {
                toggled
                    .update(cx, |editor, cx| editor.menu_toggled(open, cx))
                    .ok();
            })
            .into_any_element()
    }
}
