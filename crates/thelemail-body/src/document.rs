use std::sync::{Arc, LazyLock, Mutex};

use anyrender::ImageRenderer;
use anyrender_vello_cpu::VelloCpuImageRenderer;
use blitz_dom::{
    BaseDocument, DocumentConfig, FontContext, LocalName, Node, NodeId, QualName, local_name, ns,
};
use blitz_html::HtmlDocument;
use blitz_traits::shell::{ColorScheme, Viewport};
use parley::{Affinity, Cursor, Selection};
use thelemail_render::{Theme, fit_zoom, is_designed_doc, with_theme};

use crate::net::{MemoryOnly, NetLog};

static FONTS: LazyLock<Mutex<FontContext>> = LazyLock::new(|| {
    let mut fonts = FontContext::new();
    fonts.collection.make_shared();
    fonts.source_cache.make_shared();
    Mutex::new(fonts)
});

pub fn warm_fonts() {
    LazyLock::force(&FONTS);
}

fn fonts() -> FontContext {
    FONTS.lock().map(|fonts| fonts.clone()).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutlineRole {
    Paragraph,
    Heading(u8),
    ListItem,
    Link(String),
    Image,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutlineNode {
    pub role: OutlineRole,
    pub text: String,
    pub rect: Rect,
    pub children: Vec<OutlineNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FindMatch {
    pub rects: Vec<Rect>,
}

pub struct BodyDocument {
    doc: HtmlDocument,
    log: Arc<NetLog>,
    theme: Theme,
    width: f32,
    zoom: f32,
    scale: f32,
    designed: bool,
    height: f32,
    natural_width: f32,
}

fn color_scheme(theme: Theme) -> ColorScheme {
    match theme {
        Theme::Light => ColorScheme::Light,
        Theme::Dark => ColorScheme::Dark,
    }
}

fn theme_value(theme: Theme) -> &'static str {
    match theme {
        Theme::Light => "light",
        Theme::Dark => "dark",
    }
}

impl BodyDocument {
    pub fn new(src_doc: &str, theme: Theme, width: f32, scale: f32) -> Self {
        let log = Arc::new(NetLog::default());
        let config = DocumentConfig {
            viewport: Some(Viewport::new(1, 1, 1.0, color_scheme(theme))),
            base_url: None,
            net_provider: Some(Arc::new(MemoryOnly { log: log.clone() })),
            font_ctx: Some(fonts()),
            incremental: Some(false),
            ..DocumentConfig::default()
        };
        let doc = HtmlDocument::from_html(&with_theme(src_doc, theme), config);
        let mut body = Self {
            doc,
            log,
            theme,
            width: 0.0,
            zoom: 1.0,
            scale: scale.clamp(0.5, 4.0),
            designed: is_designed_doc(src_doc),
            height: 0.0,
            natural_width: 0.0,
        };
        body.set_width(width);
        body
    }

    pub fn net(&self) -> &NetLog {
        &self.log
    }

    pub fn theme(&self) -> Theme {
        self.theme
    }

    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn height(&self) -> f32 {
        self.height
    }

    pub fn natural_width(&self) -> f32 {
        self.natural_width
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn designed(&self) -> bool {
        self.designed
    }

    fn base(&self) -> &BaseDocument {
        &self.doc
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn set_scale(&mut self, scale: f32) {
        let scale = scale.clamp(0.5, 4.0);
        if (scale - self.scale).abs() > f32::EPSILON {
            self.scale = scale;
            let width = self.width;
            self.set_width(width);
        }
    }

    fn lay_out(&mut self, layout_width: f32, layout_height: f32) {
        let width = (layout_width * self.scale).ceil().max(1.0) as u32;
        let height = (layout_height * self.scale).ceil().max(1.0) as u32;
        let mut viewport = Viewport::new(width, height, self.scale, color_scheme(self.theme));
        viewport.zoom = 1.0;
        self.doc.set_viewport(viewport);
        self.doc.handle_messages();
        self.doc.resolve(0.0);
    }

    fn measure(&self) -> (f32, f32) {
        let Some(root) = self.base().try_root_element() else {
            return (0.0, 0.0);
        };
        let layout = root.final_layout();
        let overflow = root.scrollable_overflow();
        let width = layout.size.width.max(overflow.x1 as f32) / self.scale;
        let height = layout.size.height.max(overflow.y1 as f32) / self.scale;
        (width, height)
    }

    pub fn set_width(&mut self, width: f32) {
        let width = width.max(1.0);
        self.width = width;
        self.zoom = 1.0;
        self.lay_out(width, 1.0);
        let (natural, _) = self.measure();
        self.natural_width = natural;
        if self.designed
            && let Some(zoom) = fit_zoom(natural, width)
        {
            self.zoom = zoom;
            self.lay_out(width / zoom, 1.0);
        }
        let (_, height) = self.measure();
        self.lay_out(width / self.zoom, height);
        let (_, settled) = self.measure();
        self.height = settled * self.zoom;
    }

    pub fn set_theme(&mut self, theme: Theme) {
        if theme == self.theme {
            return;
        }
        self.theme = theme;
        let Some(root) = self.base().try_root_element().map(|root| root.id) else {
            return;
        };
        self.doc.mutate().set_attribute(
            root,
            QualName::new(None, ns!(), LocalName::from("data-theme")),
            theme_value(theme),
        );
        let width = self.width;
        self.set_width(width);
    }

    fn layout_point(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.zoom, y / self.zoom)
    }

    fn view_rect(&self, x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x: x as f32 * self.zoom,
            y: y as f32 * self.zoom,
            width: width as f32 * self.zoom,
            height: height as f32 * self.zoom,
        }
    }

    pub fn paint_tile(&mut self, top: f32, height: f32, scale: f32) -> Tile {
        self.set_scale(scale);
        let scale = self.scale;
        let device = f64::from(scale * self.zoom);
        let width_px = (self.width * scale).ceil().clamp(1.0, 16_384.0) as u32;
        let height_px = (height * scale).ceil().clamp(1.0, 16_384.0) as u32;
        self.doc.set_viewport_scroll(blitz_dom::Point {
            x: 0.0,
            y: f64::from(top / self.zoom),
        });
        let mut renderer = VelloCpuImageRenderer::new(width_px, height_px);
        let mut rgba = Vec::with_capacity((width_px * height_px * 4) as usize);
        let doc: &mut BaseDocument = &mut self.doc;
        renderer.render_to_vec(
            |scene| blitz_paint::paint_scene(scene, doc, device, width_px, height_px, 0, 0),
            &mut rgba,
        );
        self.doc
            .set_viewport_scroll(blitz_dom::Point { x: 0.0, y: 0.0 });
        to_straight_bgra(&mut rgba);
        Tile {
            width: width_px,
            height: height_px,
            bgra: rgba,
        }
    }

    fn link_of(&self, mut id: NodeId) -> Option<String> {
        loop {
            let node = self.base().get_node(id)?;
            if (node.data.is_element_with_tag_name(&local_name!("a"))
                || node.data.is_element_with_tag_name(&local_name!("area")))
                && let Some(href) = node.attr(local_name!("href"))
            {
                return Some(href.to_owned());
            }
            id = node.parent?;
        }
    }

    pub fn link_at(&self, x: f32, y: f32) -> Option<String> {
        let (x, y) = self.layout_point(x, y);
        let hit = self.base().hit(x, y)?;
        self.link_of(hit.node_id)
    }

    pub fn text_at(&self, x: f32, y: f32) -> bool {
        let (x, y) = self.layout_point(x, y);
        self.base().find_text_position(x, y).is_some()
    }

    pub fn select_from(&mut self, x: f32, y: f32) -> bool {
        let (x, y) = self.layout_point(x, y);
        match self.base().find_text_position(x, y) {
            Some((node, offset)) => {
                self.doc.set_text_selection(node, offset, node, offset);
                true
            }
            None => {
                self.doc.clear_text_selection();
                false
            }
        }
    }

    pub fn select_to(&mut self, x: f32, y: f32) -> bool {
        let (x, y) = self.layout_point(x, y);
        self.doc.extend_text_selection_to_point(x, y)
    }

    pub fn select_word(&mut self, x: f32, y: f32) -> bool {
        let (lx, ly) = self.layout_point(x, y);
        let Some((node, offset)) = self.base().find_text_position(lx, ly) else {
            return false;
        };
        let Some(text) = self
            .base()
            .get_node(node)
            .and_then(Node::element_data)
            .and_then(|data| data.inline_layout_data.as_ref())
            .map(|layout| layout.text.clone())
        else {
            return false;
        };
        let (start, end) = word_bounds(&text, offset);
        self.doc.set_text_selection(node, start, node, end);
        true
    }

    pub fn select_all(&mut self) {
        let roots = self.inline_roots();
        let (Some(&first), Some(&last)) = (roots.first(), roots.last()) else {
            return;
        };
        let end = self
            .base()
            .get_node(last)
            .and_then(Node::element_data)
            .and_then(|data| data.inline_layout_data.as_ref())
            .map_or(0, |layout| layout.text.len());
        self.doc.set_text_selection(first, 0, last, end);
    }

    pub fn clear_selection(&mut self) {
        self.doc.clear_text_selection();
    }

    pub fn has_selection(&self) -> bool {
        self.base().has_text_selection()
    }

    pub fn selected_text(&self) -> Option<String> {
        self.base()
            .get_selected_text()
            .filter(|text| !text.is_empty())
    }

    fn inline_roots(&self) -> Vec<NodeId> {
        let doc = self.base();
        let mut out = Vec::new();
        let Some(root) = doc.try_root_element() else {
            return out;
        };
        let mut stack = vec![root.id];
        while let Some(id) = stack.pop() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            if node.flags.is_inline_root()
                && node
                    .element_data()
                    .is_some_and(|data| data.inline_layout_data.is_some())
            {
                out.push(id);
            }
            let layout_children = node.layout_children.borrow();
            let children: Vec<NodeId> = match layout_children.as_ref() {
                Some(children) => children.iter().copied().collect(),
                None => node.children.iter().copied().collect(),
            };
            stack.extend(children.into_iter().rev());
        }
        out
    }

    pub fn find(&self, query: &str) -> Vec<FindMatch> {
        let needle: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
        if needle.is_empty() {
            return Vec::new();
        }
        let doc = self.base();
        let mut matches = Vec::new();
        for id in self.inline_roots() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            let Some(layout) = node
                .element_data()
                .and_then(|data| data.inline_layout_data.as_ref())
            else {
                continue;
            };
            let Some(border_box) = doc.get_client_bounding_rect(id) else {
                continue;
            };
            let final_layout = node.final_layout();
            let unit = f64::from(self.scale);
            let origin_x = border_box.x
                + f64::from(final_layout.border.left + final_layout.padding.left) / unit;
            let origin_y = border_box.y
                + f64::from(
                    final_layout.border.top + final_layout.padding.top + layout.block_offset,
                ) / unit;
            for (start, end) in match_ranges(&layout.text, &needle) {
                let selection = Selection::new(
                    Cursor::from_byte_index(&layout.layout, start, Affinity::Downstream),
                    Cursor::from_byte_index(&layout.layout, end, Affinity::Upstream),
                );
                let mut rects = Vec::new();
                selection.geometry_with(&layout.layout, |rect, _| {
                    rects.push(self.view_rect(
                        origin_x + rect.x0 / unit,
                        origin_y + rect.y0 / unit,
                        (rect.x1 - rect.x0) / unit,
                        (rect.y1 - rect.y0) / unit,
                    ));
                });
                if !rects.is_empty() {
                    matches.push(FindMatch { rects });
                }
            }
        }
        matches
    }
}

impl BodyDocument {
    fn rect_of(&self, id: NodeId) -> Option<Rect> {
        let rect = self.base().get_client_bounding_rect(id)?;
        Some(self.view_rect(rect.x, rect.y, rect.width, rect.height))
    }

    fn block_role(&self, id: NodeId) -> OutlineRole {
        let doc = self.base();
        let mut current = Some(id);
        while let Some(node) = current.and_then(|id| doc.get_node(id)) {
            if let Some(element) = node.element_data() {
                match element.name.local.as_ref() {
                    "h1" => return OutlineRole::Heading(1),
                    "h2" => return OutlineRole::Heading(2),
                    "h3" => return OutlineRole::Heading(3),
                    "h4" => return OutlineRole::Heading(4),
                    "h5" => return OutlineRole::Heading(5),
                    "h6" => return OutlineRole::Heading(6),
                    "li" => return OutlineRole::ListItem,
                    "p" | "div" | "td" | "th" | "blockquote" | "pre" | "body" => {
                        return OutlineRole::Paragraph;
                    }
                    _ => {}
                }
            }
            current = node.parent;
        }
        OutlineRole::Paragraph
    }

    fn inline_children(&self, root: NodeId, out: &mut Vec<OutlineNode>) {
        let doc = self.base();
        let Some(node) = doc.get_node(root) else {
            return;
        };
        for &child in &node.children {
            let Some(child_node) = doc.get_node(child) else {
                continue;
            };
            if child_node.data.is_element_with_tag_name(&local_name!("a"))
                && let Some(href) = child_node.attr(local_name!("href"))
                && let Some(rect) = self.rect_of(child)
            {
                out.push(OutlineNode {
                    role: OutlineRole::Link(href.to_owned()),
                    text: child_node.text_content().trim().to_owned(),
                    rect,
                    children: Vec::new(),
                });
                continue;
            }
            if child_node
                .data
                .is_element_with_tag_name(&local_name!("img"))
                && let Some(alt) = child_node.attr(local_name!("alt")).map(str::trim)
                && !alt.is_empty()
                && let Some(rect) = self.rect_of(child)
            {
                out.push(OutlineNode {
                    role: OutlineRole::Image,
                    text: alt.to_owned(),
                    rect,
                    children: Vec::new(),
                });
                continue;
            }
            if !child_node.flags.is_inline_root() {
                self.inline_children(child, out);
            }
        }
    }

    pub fn outline(&self) -> Vec<OutlineNode> {
        let doc = self.base();
        let mut out = Vec::new();
        for id in self.inline_roots() {
            let Some(node) = doc.get_node(id) else {
                continue;
            };
            let Some(text) = node
                .element_data()
                .and_then(|data| data.inline_layout_data.as_ref())
                .map(|layout| layout.text.trim().to_owned())
            else {
                continue;
            };
            let mut children = Vec::new();
            self.inline_children(id, &mut children);
            if text.is_empty() && children.is_empty() {
                continue;
            }
            let Some(rect) = self.rect_of(id) else {
                continue;
            };
            out.push(OutlineNode {
                role: self.block_role(id),
                text,
                rect,
                children,
            });
        }
        out
    }
}

pub(crate) fn to_straight_bgra(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
        pixel.swap(0, 2);
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '\''
}

pub(crate) fn word_bounds(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let offset = (0..=offset)
        .rev()
        .find(|&at| text.is_char_boundary(at))
        .unwrap_or(0);
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(offset, |(at, _)| at);
    let end = text[offset..]
        .char_indices()
        .find(|(_, c)| !is_word(*c))
        .map_or(text.len(), |(at, _)| offset + at);
    if start == end {
        let next = text[offset..]
            .chars()
            .next()
            .map_or(offset, |c| offset + c.len_utf8());
        return (offset, next);
    }
    (start, end)
}

pub(crate) fn match_ranges(text: &str, needle: &[char]) -> Vec<(usize, usize)> {
    let folded: Vec<(usize, char)> = text
        .char_indices()
        .flat_map(|(at, c)| c.to_lowercase().map(move |lower| (at, lower)))
        .collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index + needle.len() <= folded.len() {
        if folded[index..index + needle.len()]
            .iter()
            .map(|(_, c)| *c)
            .eq(needle.iter().copied())
        {
            let start = folded[index].0;
            let last = folded[index + needle.len() - 1].0;
            let end = last + text[last..].chars().next().map_or(0, char::len_utf8);
            out.push((start, end));
            index += needle.len();
        } else {
            index += 1;
        }
    }
    out
}
