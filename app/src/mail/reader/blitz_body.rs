use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use thelemail_ui::zoom::px;

use gpui_kit::accesskit;
use gpui_kit::{
    AnyElement, Bounds, Context, CursorStyle, ElementId, ImageSource, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, RenderImage,
    StatefulInteractiveElement, Styled, Window, canvas, div, img,
};
use smallvec::SmallVec;
use thelemail_body::{Body, FindMatch, Metrics, OutlineNode, OutlineRole, SelectOp, Tile};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::ColorToken;

use super::Reader;
use super::surface::{SurfaceKey, doc_theme};

pub const TILE: f32 = 512.0;
const MIN_HEIGHT: f32 = 60.0;
const PREFETCH: u32 = 1;
const KEEP: u32 = 1;
const CLICK_SLOP: f32 = 4.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Geometry {
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
}

struct Painted {
    generation: u64,
    image: Arc<RenderImage>,
}

pub struct BlitzBody {
    src: Arc<String>,
    body: Option<Body>,
    metrics: Option<Metrics>,
    opening: bool,
    started: Option<std::time::Instant>,
    failed: bool,
    width: f32,
    theme: thelemail_render::Theme,
    tiles: HashMap<u32, Painted>,
    pending: HashSet<u32>,
    retired: Vec<Arc<RenderImage>>,
    scale: f32,
    generation: u64,
    geometry: Rc<Cell<Geometry>>,
    pub hover: Option<String>,
    hover_seq: u64,
    press: Option<(Point<Pixels>, usize)>,
    dragged: bool,
    pub selected: bool,
    pub matches: Vec<FindMatch>,
    outline: Rc<Vec<OutlineNode>>,
    pub current: Option<usize>,
}

fn image(tile: Tile) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(tile.width, tile.height, tile.bgra)?;
    let frames: SmallVec<[image::Frame; 1]> = SmallVec::from_elem(image::Frame::new(buffer), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

impl BlitzBody {
    pub fn new(src: Arc<String>, theme: thelemail_render::Theme) -> Self {
        Self {
            src,
            body: None,
            metrics: None,
            opening: false,
            started: None,
            failed: false,
            width: 0.0,
            theme,
            tiles: HashMap::new(),
            pending: HashSet::new(),
            retired: Vec::new(),
            scale: 0.0,
            generation: 0,
            geometry: Rc::new(Cell::new(Geometry::default())),
            hover: None,
            hover_seq: 0,
            press: None,
            dragged: false,
            selected: false,
            matches: Vec::new(),
            outline: Rc::new(Vec::new()),
            current: None,
        }
    }

    pub fn body(&self) -> Option<&Body> {
        self.body.as_ref()
    }

    pub fn height(&self) -> Option<f32> {
        self.metrics.map(|m| m.height.max(MIN_HEIGHT))
    }

    fn content_height(&self) -> Option<f32> {
        self.metrics.map(|m| m.height)
    }

    pub fn ready(&self) -> bool {
        self.metrics.is_some()
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn top_in_window(&self) -> Option<Pixels> {
        let geometry = self.geometry.get();
        (geometry.bounds.size.width > px(0.0)).then_some(geometry.bounds.origin.y)
    }

    pub fn repaint(&mut self) {
        self.generation += 1;
    }

    fn reset_tiles(&mut self) {
        self.generation += 1;
        self.retired
            .extend(self.tiles.drain().map(|(_, painted)| painted.image));
        self.pending.clear();
    }

    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut images = std::mem::take(&mut self.retired);
        images.extend(self.tiles.drain().map(|(_, painted)| painted.image));
        images
    }
}

fn with<R>(
    reader: &mut Reader,
    key: &SurfaceKey,
    f: impl FnOnce(&mut BlitzBody) -> R,
) -> Option<R> {
    reader.blitz(key).map(f)
}

pub fn sync(
    reader: &mut Reader,
    key: &SurfaceKey,
    width: f32,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    let wanted = doc_theme(theme);
    let zoom = thelemail_ui::zoom::factor();
    let scale = window.scale_factor() * zoom;
    let Some(view) = reader.blitz(key) else {
        return;
    };
    let geometry = view.geometry.get();
    let width = if geometry.bounds.size.width > px(0.0) {
        thelemail_ui::zoom::unzoom(geometry.bounds.size.width)
    } else {
        width
    };
    if width <= 1.0 || view.failed {
        return;
    }
    if view.body.is_none() {
        if view.opening {
            return;
        }
        view.opening = true;
        view.started = Some(std::time::Instant::now());
        view.width = width;
        view.theme = wanted;
        let src = view.src.as_ref().clone();
        let key = key.clone();
        let open = Body::open(src, wanted, width, scale);
        cx.spawn(async move |this, cx| {
            let opened = open.await;
            let _ = this.update(cx, |reader, cx| {
                with(reader, &key, |view| {
                    view.opening = false;
                    match opened {
                        Some((body, metrics)) => {
                            view.body = Some(body);
                            view.metrics = Some(metrics);
                            view.reset_tiles();
                            fetch_outline(view, &key, cx);
                        }
                        None => view.failed = true,
                    }
                });
                cx.notify();
            });
        })
        .detach();
        return;
    }
    if view.opening {
        return;
    }
    let Some(body) = view.body.clone() else {
        return;
    };
    if (view.width - width).abs() >= 0.5 || view.theme != wanted {
        view.width = width;
        view.theme = wanted;
        view.opening = true;
        let key = key.clone();
        let resize = body.set_width(width);
        let retheme = body.set_theme(wanted);
        cx.spawn(async move |this, cx| {
            let _ = resize.await;
            let metrics = retheme.await;
            let _ = this.update(cx, |reader, cx| {
                with(reader, &key, |view| {
                    view.opening = false;
                    if let Some(metrics) = metrics {
                        view.metrics = Some(metrics);
                        view.generation += 1;
                        fetch_outline(view, &key, cx);
                    }
                });
                cx.notify();
            });
        })
        .detach();
        return;
    }
    if (view.scale - scale).abs() > f32::EPSILON {
        view.scale = scale;
        view.reset_tiles();
    }
    let Some(height) = view.content_height().filter(|h| *h > 0.0) else {
        return;
    };
    let Some((first, last)) = visible_tiles(geometry, height) else {
        return;
    };
    let lo = first.saturating_sub(PREFETCH);
    let hi = (last + PREFETCH).min(((height / TILE).ceil() as u32).saturating_sub(1));
    let evicted: Vec<u32> = view
        .tiles
        .keys()
        .copied()
        .filter(|index| *index + KEEP < first || *index > last + KEEP)
        .collect();
    for index in evicted {
        if let Some(painted) = view.tiles.remove(&index) {
            view.retired.push(painted.image);
        }
    }
    for image in std::mem::take(&mut view.retired) {
        cx.drop_image(image, Some(window));
    }
    let generation = view.generation;
    for index in lo..=hi {
        let fresh = view
            .tiles
            .get(&index)
            .is_some_and(|painted| painted.generation == generation);
        if fresh || view.pending.contains(&index) {
            continue;
        }
        view.pending.insert(index);
        let top = index as f32 * TILE;
        let band = TILE.min(height - top).max(1.0);
        let paint = body.paint(top, band, scale);
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let tile = paint.await;
            let image = cx
                .background_executor()
                .spawn(async move { tile.and_then(image) })
                .await;
            let _ = this.update(cx, |reader, cx| {
                with(reader, &key, |view| {
                    view.pending.remove(&index);
                    if let Some(image) = image {
                        if let Some(old) = view.tiles.insert(index, Painted { generation, image }) {
                            view.retired.push(old.image);
                        }
                        if let Some(started) = view.started.take() {
                            tracing::info!(
                                "reader: plain body painted in {:.1} ms",
                                started.elapsed().as_secs_f64() * 1000.0
                            );
                        }
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn fetch_outline(view: &BlitzBody, key: &SurfaceKey, cx: &mut Context<Reader>) {
    let Some(body) = view.body.clone() else {
        return;
    };
    let key = key.clone();
    let outline = body.outline();
    cx.spawn(async move |this, cx| {
        let outline = outline.await;
        let _ = this.update(cx, |reader, _| {
            with(reader, &key, |view| view.outline = Rc::new(outline));
        });
    })
    .detach();
}

pub(super) fn a11y_node(node: &OutlineNode, origin: Point<Pixels>, scale: f32) -> accesskit::Node {
    let role = match &node.role {
        OutlineRole::Paragraph => accesskit::Role::Paragraph,
        OutlineRole::Heading(_) => accesskit::Role::Heading,
        OutlineRole::ListItem => accesskit::Role::ListItem,
        OutlineRole::Link(_) => accesskit::Role::Link,
        OutlineRole::Image => accesskit::Role::Image,
    };
    let mut out = accesskit::Node::new(role);
    out.set_label(node.text.clone());
    if let OutlineRole::Heading(level) = node.role {
        out.set_level(usize::from(level));
    }
    if let OutlineRole::Link(href) = &node.role {
        out.set_url(href.clone());
        out.add_action(accesskit::Action::Click);
    }
    let zoom = thelemail_ui::zoom::factor();
    let x = (f32::from(origin.x) + node.rect.x * zoom) * scale;
    let y = (f32::from(origin.y) + node.rect.y * zoom) * scale;
    out.set_bounds(accesskit::Rect {
        x0: f64::from(x),
        y0: f64::from(y),
        x1: f64::from(x + node.rect.width * zoom * scale),
        y1: f64::from(y + node.rect.height * zoom * scale),
    });
    out
}

fn visible_tiles(geometry: Geometry, height: f32) -> Option<(u32, u32)> {
    let bounds = geometry.bounds;
    if bounds.size.width <= px(0.0) {
        return Some((0, 0));
    }
    let top = thelemail_ui::zoom::unzoom(geometry.clip.top() - bounds.top()).max(0.0);
    let bottom = thelemail_ui::zoom::unzoom(geometry.clip.bottom() - bounds.top()).min(height);
    if bottom <= top {
        return None;
    }
    Some(((top / TILE) as u32, ((bottom - 1.0).max(0.0) / TILE) as u32))
}

fn local(view: &BlitzBody, position: Point<Pixels>) -> (f32, f32) {
    let origin = view.geometry.get().bounds.origin;
    (
        thelemail_ui::zoom::unzoom(position.x - origin.x),
        thelemail_ui::zoom::unzoom(position.y - origin.y),
    )
}

fn hover(reader: &mut Reader, key: &SurfaceKey, position: Point<Pixels>, cx: &mut Context<Reader>) {
    let Some(view) = reader.blitz(key) else {
        return;
    };
    let Some(body) = view.body.clone() else {
        return;
    };
    let (x, y) = local(view, position);
    if let Some((start, _)) = view.press {
        let (sx, sy) = local(view, start);
        if !view.dragged && (x - sx).hypot(y - sy) < CLICK_SLOP {
            return;
        }
        view.dragged = true;
        let key = key.clone();
        let extend = body.select(SelectOp::To(x, y));
        cx.spawn(async move |this, cx| {
            if extend.await {
                let _ = this.update(cx, |reader, cx| {
                    with(reader, &key, |view| {
                        view.selected = true;
                        view.repaint();
                    });
                    cx.notify();
                });
            }
        })
        .detach();
        return;
    }
    view.hover_seq += 1;
    let seq = view.hover_seq;
    let key = key.clone();
    let probe = body.link_at(x, y);
    cx.spawn(async move |this, cx| {
        let href = probe.await;
        let _ = this.update(cx, |reader, cx| {
            let changed = with(reader, &key, |view| {
                if view.hover_seq != seq || view.hover == href {
                    return false;
                }
                view.hover = href;
                true
            });
            if changed == Some(true) {
                reader.hover_changed(cx);
            }
        });
    })
    .detach();
}

fn press(
    reader: &mut Reader,
    key: &SurfaceKey,
    position: Point<Pixels>,
    clicks: usize,
    cx: &mut Context<Reader>,
) {
    reader.clear_other_selections(key, cx);
    let Some(view) = reader.blitz(key) else {
        return;
    };
    let Some(body) = view.body.clone() else {
        return;
    };
    let (x, y) = local(view, position);
    view.press = Some((position, clicks));
    view.dragged = false;
    let op = match clicks {
        2 => SelectOp::Word(x, y),
        n if n >= 3 => SelectOp::All,
        _ => SelectOp::From(x, y),
    };
    let key = key.clone();
    let select = body.select(op);
    cx.spawn(async move |this, cx| {
        let _ = select.await;
        let _ = this.update(cx, |reader, cx| {
            with(reader, &key, |view| {
                view.selected = !matches!(op, SelectOp::From(..));
                view.repaint();
            });
            cx.notify();
        });
    })
    .detach();
}

fn release(reader: &mut Reader, key: &SurfaceKey, cx: &mut Context<Reader>) {
    let Some(view) = reader.blitz(key) else {
        return;
    };
    let press = view.press.take();
    let dragged = std::mem::take(&mut view.dragged);
    let Some((position, 1)) = press else {
        return;
    };
    if dragged {
        return;
    }
    let Some(body) = view.body.clone() else {
        return;
    };
    let (x, y) = local(view, position);
    let probe = body.link_at(x, y);
    let selection = body.selected_text();
    cx.spawn(async move |this, cx| {
        let href = probe.await;
        let selected = selection.await.is_some();
        if let Some(href) = href.filter(|_| !selected) {
            let _ = this.update(cx, |reader, cx| reader.follow_link(&href, cx));
        }
    })
    .detach();
}

pub fn element(
    reader: &mut Reader,
    key: &SurfaceKey,
    theme: Theme,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let Some(view) = reader.blitz(key) else {
        return div().into_any_element();
    };
    let painted = view.content_height().unwrap_or_default();
    let Some(height) = view.height() else {
        let geometry = view.geometry.clone();
        return div()
            .w_full()
            .h(px(1.0))
            .child(
                canvas(
                    move |bounds, window, _| {
                        geometry.set(Geometry {
                            bounds,
                            clip: window.content_mask().bounds,
                        });
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
            .into_any_element();
    };
    let width = view.metrics.map_or(0.0, |m| m.width);
    let mut tiles: Vec<(u32, Arc<RenderImage>)> = view
        .tiles
        .iter()
        .map(|(index, painted)| (*index, painted.image.clone()))
        .collect();
    tiles.sort_by_key(|(index, _)| *index);
    let marks = theme.color(ColorToken::Warning500).opacity(0.32);
    let current_mark = theme.color(ColorToken::Warning500).opacity(0.7);
    let highlights: Vec<AnyElement> = view
        .matches
        .iter()
        .enumerate()
        .flat_map(|(at, found)| {
            let color = if view.current == Some(at) {
                current_mark
            } else {
                marks
            };
            found.rects.iter().map(move |rect| {
                div()
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.width))
                    .h(px(rect.height))
                    .rounded(px(2.0))
                    .bg(color)
                    .into_any_element()
            })
        })
        .collect();
    let pointer = view.hover.is_some();
    let geometry = view.geometry.clone();
    let entity = cx.entity().downgrade();
    let (down_key, move_key, up_key) = (key.clone(), key.clone(), key.clone());
    let (down_this, move_this, up_this) = (entity.clone(), entity.clone(), entity.clone());
    let element_id = ElementId::Name(format!("blitz-{}", key.element_name()).into());
    let outline = view.outline.clone();
    let a11y_geometry = view.geometry.clone();
    let a11y_scale = (view.scale / thelemail_ui::zoom::factor()).max(1.0);
    let links: Rc<RefCell<Vec<(accesskit::NodeId, String)>>> = Rc::default();
    let found = links.clone();
    let follow = entity.clone();
    div()
        .id(element_id)
        .role(accesskit::Role::Document)
        .a11y_synthetic_children(move |builder| {
            let origin = a11y_geometry.get().bounds.origin;
            let mut found = found.borrow_mut();
            found.clear();
            let mut index = 0usize;
            for node in outline.iter() {
                for node in std::iter::once(node).chain(node.children.iter()) {
                    let id = builder.synthetic_node_id(index);
                    builder.push_child(id, a11y_node(node, origin, a11y_scale));
                    if let OutlineRole::Link(href) = &node.role {
                        found.push((id, href.to_string()));
                    }
                    index += 1;
                }
            }
        })
        .relative()
        .w_full()
        .h(px(height))
        .cursor(if pointer {
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        })
        .child(
            canvas(
                move |bounds, window, cx| {
                    let next = Geometry {
                        bounds,
                        clip: window.content_mask().bounds,
                    };
                    let previous = geometry.replace(next);
                    if previous.clip != next.clip || previous.bounds != next.bounds {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    }
                },
                move |_, _, window, _| {
                    for (id, href) in links.borrow().iter() {
                        let follow = follow.clone();
                        let href = href.clone();
                        window.on_a11y_action(*id, accesskit::Action::Click, move |_, _, cx| {
                            let _ = follow.update(cx, |reader, cx| reader.follow_link(&href, cx));
                        });
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .children(tiles.into_iter().map(move |(index, image)| {
            let top = index as f32 * TILE;
            div()
                .absolute()
                .left_0()
                .top(px(top))
                .w(px(width))
                .h(px(TILE.min(painted - top)))
                .child(img(ImageSource::Render(image)).size_full())
        }))
        .children(highlights)
        .on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let _ = down_this.update(cx, |reader, cx| {
                window.focus(&reader.heading, cx);
                cx.stop_propagation();
                gpui_kit::base::TextSelection::clear(window, cx);
                press(reader, &down_key, event.position, event.click_count, cx);
            });
        })
        .on_mouse_move(move |event, _, cx| {
            let _ = move_this.update(cx, |reader, cx| {
                hover(reader, &move_key, event.position, cx);
            });
        })
        .on_mouse_up(MouseButton::Left, {
            let up_this = up_this.clone();
            let up_key = up_key.clone();
            move |_, _, cx| {
                let _ = up_this.update(cx, |reader, cx| release(reader, &up_key, cx));
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            let _ = up_this.update(cx, |reader, cx| release(reader, &up_key, cx));
        })
        .into_any_element()
}
