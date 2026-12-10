use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use thelemail_ui::zoom::px;

use gpui_kit::accesskit;
use gpui_kit::{
    AnyElement, Bounds, Context, ElementId, ImageSource, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderImage, StatefulInteractiveElement, Styled, Task, Window, canvas,
    div, img,
};
#[cfg(target_os = "macos")]
use smallvec::SmallVec;
#[cfg(target_os = "macos")]
use thelemail_body::{Body, OutlineNode, OutlineRole};
use thelemail_render::CSP;
use thelemail_render::{Theme as DocTheme, with_theme};
use thelemail_ui::overlay;
use thelemail_ui::theme::Theme;

use super::Reader;
use super::blitz_body::a11y_node;
use super::surface::{SurfaceKey, doc_theme};

#[cfg(target_os = "macos")]
pub const SCHEME: &str = "thelemail-body";
const ORIGIN: &str = "thelemail-body://message/";
const MIN_HEIGHT: f32 = 60.0;
pub const PILL_BAND: f32 = 30.0;
const FIT_SCRIPT: &str = "(function(){var r=document.documentElement,b=document.body;r.style.zoom='';var a=window.innerWidth,n=r.scrollWidth,z=1;if(b){var g=document.createRange();g.selectNodeContents(b);n=Math.max(n,Math.ceil(g.getBoundingClientRect().right));}if(r.classList.contains('designed')&&n>a+1){z=a/n;r.style.zoom=String(z);}var t=r.getBoundingClientRect().height,h=Math.max(t,b?b.getBoundingClientRect().bottom:0);if(Math.abs(t-window.innerHeight)<1){h=Math.max(h,r.scrollHeight,b?b.scrollHeight:0);}return Math.ceil(h)+'|'+z;})()";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Geometry {
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
}

impl Geometry {
    fn visible(self) -> Bounds<Pixels> {
        self.bounds.intersect(&self.clip)
    }

    fn area(self) -> f32 {
        let v = self.visible();
        f32::from(v.size.width).max(0.0) * f32::from(v.size.height).max(0.0)
    }
}

const OUTLINE_STEP: f32 = 8.0;

pub struct WebSlot {
    src: Arc<String>,
    height: Option<f32>,
    width: f32,
    theme: Option<DocTheme>,
    snapshot: Option<(Arc<RenderImage>, f32, f32)>,
    geometry: Rc<Cell<Geometry>>,
    outline: Rc<Vec<OutlineNode>>,
    outline_width: f32,
    outline_job: u64,
}

impl WebSlot {
    pub fn new(src: Arc<String>) -> Self {
        Self {
            src,
            height: None,
            width: 0.0,
            theme: None,
            snapshot: None,
            geometry: Rc::new(Cell::new(Geometry::default())),
            outline: Rc::new(Vec::new()),
            outline_width: 0.0,
            outline_job: 0,
        }
    }

    pub fn ready(&self) -> bool {
        self.height.is_some()
    }

    pub fn top_in_window(&self) -> Option<Pixels> {
        let geometry = self.geometry.get();
        (geometry.bounds.size.width > px(0.0)).then_some(geometry.bounds.origin.y)
    }

    pub fn take_images(&mut self) -> Vec<Arc<RenderImage>> {
        self.snapshot
            .take()
            .map(|(image, _, _)| image)
            .into_iter()
            .collect()
    }

    pub fn src(&self) -> &str {
        &self.src
    }
}

#[cfg(target_os = "macos")]
pub enum WebEvent {
    Loaded(String),
    Open(String),
}

#[derive(Default)]
pub struct Served {
    current: String,
    docs: HashMap<String, String>,
}

pub struct WebHost {
    #[cfg(target_os = "macos")]
    clip: Rc<super::web_mac::Clip>,
    _view: gpui_webview::WebView,
    served: Arc<Mutex<Served>>,
    bound: Option<SurfaceKey>,
    token: u64,
    started: Option<std::time::Instant>,
    loaded: bool,
    measuring: bool,
    covered: bool,
    #[cfg(target_os = "macos")]
    hover_busy: bool,
    snapshot_busy: bool,
    zoom: f32,
    settled: Option<(Bounds<Pixels>, std::time::Instant)>,
    snapped: Option<Bounds<Pixels>>,
    #[cfg(target_os = "macos")]
    _monitor: super::web_mac::Monitor,
    _pump: Task<()>,
    _pointer: Task<()>,
}

fn serve_doc(html: &str) -> String {
    let lock = "<style>html,body{overflow:hidden!important}</style></head>";
    html.replacen("</head>", lock, 1)
}

#[cfg(target_os = "macos")]
fn respond(
    served: &Arc<Mutex<Served>>,
    uri: &str,
) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    use wry::http::{Response, StatusCode, header};
    let body = served
        .lock()
        .ok()
        .filter(|served| served.current == uri)
        .and_then(|served| served.docs.get(uri).cloned());
    match body {
        Some(html) => Response::builder()
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CONTENT_SECURITY_POLICY, CSP)
            .header(header::CACHE_CONTROL, "no-store")
            .body(std::borrow::Cow::Owned(html.into_bytes()))
            .unwrap_or_default(),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(std::borrow::Cow::Borrowed(&[][..]))
            .unwrap_or_default(),
    }
}

#[cfg(target_os = "macos")]
pub fn builder(
    served_doc: Option<(String, String)>,
    events: Option<async_channel::Sender<WebEvent>>,
) -> (wry::WebViewBuilder<'static>, Arc<Mutex<Served>>) {
    let served = Arc::new(Mutex::new(Served::default()));
    if let Some((uri, html)) = served_doc
        && let Ok(mut lock) = served.lock()
    {
        lock.current = uri.clone();
        lock.docs.insert(uri, html);
    }
    let serving = served.clone();
    let navigating = served.clone();
    let (opens, windows, loads) = (events.clone(), events.clone(), events);
    let builder = wry::WebViewBuilder::new()
        .with_visible(false)
        .with_incognito(true)
        .with_devtools(false)
        .with_javascript_disabled()
        .with_transparent(true)
        .with_hotkeys_zoom(false)
        .with_back_forward_navigation_gestures(false)
        .with_accept_first_mouse(true)
        .with_custom_protocol(SCHEME.to_owned(), move |_, request| {
            respond(&serving, &request.uri().to_string())
        })
        .with_navigation_handler(move |url| {
            let current = navigating
                .lock()
                .map(|s| s.current.clone())
                .unwrap_or_default();
            if !current.is_empty() && url == current {
                return true;
            }
            if let Some(tx) = &opens {
                let _ = tx.try_send(WebEvent::Open(url));
            }
            false
        })
        .with_new_window_req_handler(move |url, _| {
            if let Some(tx) = &windows {
                let _ = tx.try_send(WebEvent::Open(url));
            }
            wry::NewWindowResponse::Deny
        })
        .with_download_started_handler(|_, _| false)
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, wry::PageLoadEvent::Finished)
                && let Some(tx) = &loads
            {
                let _ = tx.try_send(WebEvent::Loaded(url));
            }
        });
    (builder, served)
}

#[cfg(target_os = "macos")]
fn snapshot_image(pixels: (u32, u32, Vec<u8>)) -> Option<Arc<RenderImage>> {
    let (w, h, bgra) = pixels;
    let buffer = image::RgbaImage::from_raw(w, h, bgra)?;
    let frames: SmallVec<[image::Frame; 1]> = SmallVec::from_elem(image::Frame::new(buffer), 1);
    Some(Arc::new(RenderImage::new(frames)))
}

impl WebHost {
    #[cfg(target_os = "macos")]
    fn build(window: &mut Window, cx: &mut Context<Reader>) -> Option<Self> {
        use wry::WebViewExtMacOS as _;
        let (events_tx, events_rx) = async_channel::unbounded();
        let (builder, served) = builder(None, Some(events_tx));
        let view = match gpui_webview::WebView::build(builder, window, cx) {
            Ok(view) => view,
            Err(err) => {
                tracing::warn!("reader: the body webview did not open: {err}");
                return None;
            }
        };
        let wk = view.raw().webview();
        if !super::web_mac::attach_rules(&wk) {
            tracing::warn!("reader: the body content rules are missing; refusing to load bodies");
            return None;
        }
        let clip = Rc::new(super::web_mac::Clip::new(wk.into_super())?);
        let (pointer_tx, pointer_rx) = async_channel::unbounded();
        let monitor = super::web_mac::Monitor::new(clip.clone(), pointer_tx);
        let pump = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events_rx.recv().await {
                if this
                    .update_in(cx, |reader, window, cx| {
                        web_event(reader, event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let pointer = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = pointer_rx.recv().await {
                if this
                    .update_in(cx, |reader, window, cx| pointer(reader, event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        Some(Self {
            clip,
            _view: view,
            served,
            bound: None,
            token: 0,
            started: None,
            loaded: false,
            measuring: false,
            covered: false,
            hover_busy: false,
            snapshot_busy: false,
            zoom: 1.0,
            settled: None,
            snapped: None,
            _monitor: monitor,
            _pump: pump,
            _pointer: pointer,
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn build(_: &mut Window, _: &mut Context<Reader>) -> Option<Self> {
        None
    }

    fn load(&mut self, key: &SurfaceKey, html: String) {
        self.token += 1;
        let uri = format!("{ORIGIN}{}", self.token);
        if let Ok(mut served) = self.served.lock() {
            served.docs.clear();
            served.docs.insert(uri.clone(), serve_doc(&html));
            served.current = uri.clone();
        }
        self.bound = Some(key.clone());
        self.snapped = None;
        self.settled = None;
        self.started = Some(std::time::Instant::now());
        self.loaded = false;
        self.measuring = false;
        #[cfg(target_os = "macos")]
        {
            self.clip.hide();
            let _ = self._view.raw().load_url(&uri);
        }
    }

    fn unbind(&mut self) {
        if self.bound.take().is_none() {
            return;
        }
        self.loaded = false;
        self.measuring = false;
        if let Ok(mut served) = self.served.lock() {
            served.docs.clear();
            served.current.clear();
        }
        #[cfg(target_os = "macos")]
        self.clip.hide();
    }

    #[cfg(target_os = "macos")]
    fn current_uri(&self) -> String {
        self.served
            .lock()
            .map(|served| served.current.clone())
            .unwrap_or_default()
    }
}

#[cfg(target_os = "macos")]
fn web_event(reader: &mut Reader, event: WebEvent, window: &mut Window, cx: &mut Context<Reader>) {
    match event {
        WebEvent::Open(url) => reader.follow_link(&url, cx),
        WebEvent::Loaded(url) => {
            let Some(host) = reader.web.as_mut() else {
                return;
            };
            if url != host.current_uri() {
                return;
            }
            host.loaded = true;
            measure(reader, window, cx);
        }
    }
}

fn measure(reader: &mut Reader, window: &mut Window, cx: &mut Context<Reader>) {
    let Some(host) = reader.web.as_mut() else {
        return;
    };
    let Some(key) = host.bound.clone() else {
        return;
    };
    if host.measuring || !host.loaded {
        return;
    }
    host.measuring = true;
    let (tx, rx) = async_channel::bounded::<String>(1);
    let script = host
        ._view
        .raw()
        .evaluate_script_with_callback(FIT_SCRIPT, move |out| {
            let _ = tx.try_send(out);
        });
    if script.is_err() {
        host.measuring = false;
        return;
    }
    cx.spawn_in(window, async move |this, cx| {
        let out = rx.recv().await.unwrap_or_default();
        let _ = this.update(cx, |reader, cx| {
            let measured = parse_fit(&out);
            if let Some(host) = reader.web.as_mut() {
                host.measuring = false;
                if let Some(started) = host.started.take() {
                    tracing::info!(
                        "reader: designed body ready in {:.1} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            if let Some(slot) = reader.web_slot(&key)
                && let Some(height) = measured
            {
                slot.height = Some(height.max(MIN_HEIGHT));
            }
            cx.notify();
        });
    })
    .detach();
}

fn parse_fit(out: &str) -> Option<f32> {
    let text = out.trim().trim_matches('"');
    let (height, _) = text.split_once('|')?;
    height
        .parse::<f32>()
        .ok()
        .filter(|h| h.is_finite() && *h > 0.0)
}

fn take_snapshot(reader: &mut Reader, window: &mut Window, cx: &mut Context<Reader>) {
    #[cfg(target_os = "macos")]
    {
        let Some(host) = reader.web.as_mut() else {
            return;
        };
        let Some(key) = host.bound.clone() else {
            return;
        };
        if host.snapshot_busy || host.clip.hidden() {
            return;
        }
        host.snapshot_busy = true;
        let geometry = reader
            .web_slot(&key)
            .map(|slot| slot.geometry.get())
            .unwrap_or_default();
        let visible = geometry.visible();
        let top = f32::from(visible.origin.y - geometry.bounds.origin.y);
        let height = f32::from(visible.size.height);
        let (tx, rx) = async_channel::bounded(1);
        let Some(host) = reader.web.as_ref() else {
            return;
        };
        let area = objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(0.0, f64::from(top)),
            objc2_foundation::NSSize::new(f64::from(geometry.bounds.size.width), f64::from(height)),
        );
        super::web_mac::snapshot(host.clip.webview(), area, move |pixels| {
            let _ = tx.try_send(pixels);
        });
        cx.spawn_in(window, async move |this, cx| {
            let pixels = rx.recv().await.ok().flatten();
            let image = pixels.and_then(snapshot_image);
            let _ = this.update(cx, |reader, cx| {
                if let Some(host) = reader.web.as_mut() {
                    host.snapshot_busy = false;
                }
                if let (Some(slot), Some(image)) = (reader.web_slot(&key), image)
                    && let Some((old, _, _)) = slot.snapshot.replace((
                        image,
                        top / thelemail_ui::zoom::factor(),
                        height / thelemail_ui::zoom::factor(),
                    ))
                {
                    reader.retired.push(old);
                }
                cx.notify();
            });
        })
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (reader, window, cx);
}

#[cfg(target_os = "macos")]
fn pointer(
    reader: &mut Reader,
    event: super::web_mac::Pointer,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    use super::web_mac::Pointer;
    match event {
        Pointer::Scrolled(dy) => reader.scroll_by(dy as f32, window, cx),
        Pointer::Pressed => thelemail_ui::overlay::press_outside(window, cx),
        Pointer::Moved(x, y) => {
            let Some(host) = reader.web.as_mut() else {
                return;
            };
            if host.hover_busy {
                return;
            }
            host.hover_busy = true;
            let zoom = f64::from(host.zoom);
            let (x, y) = (x / zoom, y / zoom);
            let script = format!(
                "(function(){{var e=document.elementFromPoint({x},{y});var a=e&&e.closest('a[href],area[href]');return a?a.getAttribute('href'):'';}})()"
            );
            let (tx, rx) = async_channel::bounded::<String>(1);
            let sent = host
                ._view
                .raw()
                .evaluate_script_with_callback(&script, move |out| {
                    let _ = tx.try_send(out);
                });
            if sent.is_err() {
                host.hover_busy = false;
                return;
            }
            cx.spawn_in(window, async move |this, cx| {
                let out = rx.recv().await.unwrap_or_default();
                let href: Option<String> = serde_json::from_str::<String>(&out)
                    .ok()
                    .filter(|href| !href.is_empty());
                let _ = this.update(cx, |reader, cx| {
                    if let Some(host) = reader.web.as_mut() {
                        host.hover_busy = false;
                    }
                    reader.set_web_hover(href, cx);
                });
            })
            .detach();
        }
    }
}

pub fn sync(
    reader: &mut Reader,
    key: &SurfaceKey,
    theme: Theme,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    let wanted = doc_theme(theme);
    let Some(slot) = reader.web_slot(key) else {
        return;
    };
    let geometry = slot.geometry.get();
    let width = f32::from(geometry.bounds.size.width);
    let stale = slot.theme != Some(wanted) || (slot.width - width).abs() >= 0.5;
    slot.theme = Some(wanted);
    slot.width = width;
    let css = width / thelemail_ui::zoom::factor();
    if width > 1.0 && (slot.outline_width - css).abs() >= OUTLINE_STEP {
        slot.outline_width = css;
        slot.outline_job += 1;
        let job = slot.outline_job;
        let src = slot.src.as_ref().clone();
        let key = key.clone();
        let open = Body::open(src, wanted, css, 1.0);
        cx.spawn(async move |this, cx| {
            let Some((body, _)) = open.await else {
                return;
            };
            let outline = body.outline().await;
            let _ = this.update(cx, |reader, cx| {
                if let Some(slot) = reader.web_slot(&key)
                    && slot.outline_job == job
                {
                    slot.outline = Rc::new(outline);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    if !stale {
        return;
    }
    let bound = reader.web.as_ref().and_then(|h| h.bound.as_ref()) == Some(key);
    if bound && width > 1.0 {
        if let Some(host) = reader.web.as_mut() {
            let value = match wanted {
                DocTheme::Light => "light",
                DocTheme::Dark => "dark",
            };
            let _ = host._view.raw().evaluate_script(&format!(
                "document.documentElement.setAttribute('data-theme','{value}')"
            ));
            host.measuring = false;
        }
        measure(reader, window, cx);
    }
}

fn pick(reader: &mut Reader) -> Option<SurfaceKey> {
    let mut best: Option<(SurfaceKey, f32)> = None;
    let mut unmeasured: Option<SurfaceKey> = None;
    for (key, slot) in reader.web_slots() {
        let geometry = slot.geometry.get();
        if geometry.bounds.size.width <= px(1.0) {
            continue;
        }
        if slot.height.is_none() && unmeasured.is_none() {
            unmeasured = Some(key.clone());
        }
        let area = geometry.area();
        if area > 0.0 && best.as_ref().is_none_or(|(_, a)| area > *a) {
            best = Some((key.clone(), area));
        }
    }
    best.map(|(key, _)| key).or(unmeasured)
}

pub fn frame(reader: &mut Reader, theme: Theme, window: &mut Window, cx: &mut Context<Reader>) {
    let mounted = reader
        .web
        .as_ref()
        .and_then(|host| host.bound.clone())
        .is_some_and(|key| reader.web_slots().any(|(k, _)| *k == key));
    if !mounted && let Some(host) = reader.web.as_mut() {
        host.unbind();
    }
    if reader.web_slots().next().is_none() {
        if reader.open.is_none() || reader.bodies_settled() {
            reader.web = None;
        }
        return;
    }
    let Some(target) = pick(reader) else {
        #[cfg(target_os = "macos")]
        if let Some(host) = reader.web.as_ref() {
            host.clip.hide();
        }
        return;
    };
    if reader.web.is_none() {
        #[cfg(target_os = "macos")]
        {
            if !super::web_mac::rules_ready() {
                if !reader.web_waiting {
                    reader.web_waiting = true;
                    let (tx, rx) = async_channel::bounded::<bool>(1);
                    super::web_mac::with_rules(move |ok| {
                        let _ = tx.try_send(ok);
                    });
                    cx.spawn(async move |this, cx| {
                        let _ = rx.recv().await;
                        let _ = this.update(cx, |reader, cx| {
                            reader.web_waiting = false;
                            cx.notify();
                        });
                    })
                    .detach();
                }
                return;
            }
        }
        reader.web = WebHost::build(window, cx);
        if reader.web.is_none() {
            return;
        }
    }
    let wanted = doc_theme(theme);
    let rebind = reader.web.as_ref().and_then(|h| h.bound.clone()) != Some(target.clone());
    if rebind {
        let Some(html) = reader
            .web_slot(&target)
            .map(|slot| with_theme(slot.src(), wanted))
        else {
            return;
        };
        if let Some(host) = reader.web.as_mut() {
            host.load(&target, html);
        }
    }
    let zoom = thelemail_ui::zoom::factor();
    if let Some(host) = reader.web.as_mut()
        && (host.zoom - zoom).abs() > f32::EPSILON
    {
        host.zoom = zoom;
        let _ = host._view.raw().zoom(f64::from(zoom));
        host.measuring = false;
        if host.loaded {
            measure(reader, window, cx);
        }
    }
    let covered = overlay::covered(window, cx);
    if let Some(host) = reader.web.as_mut()
        && host.covered != covered
    {
        host.covered = covered;
        cx.notify();
    }
    keep_snapshot(reader, window, cx);
}

const SETTLE: std::time::Duration = std::time::Duration::from_millis(200);

fn keep_snapshot(reader: &mut Reader, window: &mut Window, cx: &mut Context<Reader>) {
    let Some(key) = reader
        .web
        .as_ref()
        .filter(|host| host.loaded && !host.covered && !host.snapshot_busy)
        .and_then(|host| host.bound.clone())
    else {
        return;
    };
    let Some(visible) = reader
        .web_slot(&key)
        .filter(|slot| slot.height.is_some())
        .map(|slot| slot.geometry.get().visible())
        .filter(|visible| !visible.is_empty())
    else {
        return;
    };
    let Some(host) = reader.web.as_mut() else {
        return;
    };
    if host.snapped == Some(visible) {
        return;
    }
    match host.settled {
        Some((at, since)) if at == visible && since.elapsed() >= SETTLE => {
            host.snapped = Some(visible);
            take_snapshot(reader, window, cx);
        }
        Some((at, _)) if at == visible => {}
        _ => {
            host.settled = Some((visible, std::time::Instant::now()));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTLE).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }
}

pub fn element(
    reader: &mut Reader,
    key: &SurfaceKey,
    window: &mut Window,
    cx: &mut Context<Reader>,
) -> AnyElement {
    let bound = reader.web.as_ref().and_then(|h| h.bound.as_ref()) == Some(key);
    let live = bound && reader.web.as_ref().is_some_and(|h| h.loaded && !h.covered);
    let Some(slot) = reader.web_slot(key) else {
        return div().into_any_element();
    };
    let height = slot.height;
    let geometry = slot.geometry.clone();
    let snapshot = slot.snapshot.clone();
    let outline = slot.outline.clone();
    let entity = cx.entity().downgrade();
    let surface_id = ElementId::Name(format!("web-{}", key.element_name()).into());
    let tracker = overlay::native_surface(surface_id, window, cx);
    let key = key.clone();
    let links: Rc<RefCell<Vec<(accesskit::NodeId, String)>>> = Rc::default();
    let found = links.clone();
    let follow = entity.clone();
    let a11y_geometry = geometry.clone();
    let device = window.scale_factor();
    let mut root = div()
        .id(ElementId::Name(
            format!("web-doc-{}", key.element_name()).into(),
        ))
        .role(accesskit::Role::Document)
        .a11y_synthetic_children(move |builder| {
            let origin = a11y_geometry.get().bounds.origin;
            let mut found = found.borrow_mut();
            found.clear();
            let mut index = 0usize;
            for node in outline.iter() {
                for node in std::iter::once(node).chain(node.children.iter()) {
                    let id = builder.synthetic_node_id(index);
                    builder.push_child(id, a11y_node(node, origin, device));
                    if let OutlineRole::Link(href) = &node.role {
                        found.push((id, href.to_string()));
                    }
                    index += 1;
                }
            }
        })
        .relative()
        .w_full();
    root = match height {
        Some(h) => root.h(px(h)),
        None => root.h(px(1.0)),
    };
    root.child(
        canvas(
            move |bounds, window, cx| {
                let next = Geometry {
                    bounds,
                    clip: window.content_mask().bounds,
                };
                let previous = geometry.replace(next);
                let _ = entity.update(cx, |reader, cx| {
                    place(reader, &key, live, next);
                    if previous != next {
                        cx.notify();
                    }
                });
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
    .children(snapshot_layer(snapshot.filter(|_| !live)))
    .child(tracker)
    .into_any_element()
}

fn place(reader: &mut Reader, key: &SurfaceKey, live: bool, geometry: Geometry) {
    #[cfg(target_os = "macos")]
    {
        let Some(host) = reader.web.as_ref() else {
            return;
        };
        if host.bound.as_ref() != Some(key) {
            return;
        }
        let visible = geometry.visible();
        let measuring = reader
            .web_slot(key)
            .is_some_and(|slot| slot.height.is_none());
        let Some(host) = reader.web.as_ref() else {
            return;
        };
        if measuring {
            let parked = Bounds {
                origin: gpui_kit::point(px(-20_000.0), px(0.0)),
                size: gpui_kit::size(geometry.bounds.size.width, px(1.0)),
            };
            host.clip.place(parked, parked);
            return;
        }
        let mut visible = visible;
        let pill = if reader.link_pill.is_some() {
            PILL_BAND
        } else {
            0.0
        };
        let band = pill.max(reader.dock_band);
        if band > 0.0 {
            let floor = geometry.clip.bottom() - px(band);
            if visible.bottom() > floor {
                visible.size.height = (floor - visible.origin.y).max(px(0.0));
            }
        }
        let Some(host) = reader.web.as_ref() else {
            return;
        };
        if !live || visible.is_empty() {
            host.clip.hide();
            return;
        }
        host.clip.place(geometry.bounds, visible);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (reader, key, live, geometry);
}

fn snapshot_layer(snapshot: Option<(Arc<RenderImage>, f32, f32)>) -> Option<gpui_kit::Div> {
    let (image, top, height) = snapshot?;
    Some(
        div()
            .absolute()
            .left_0()
            .top(px(top))
            .w_full()
            .h(px(height))
            .child(img(ImageSource::Render(image)).size_full()),
    )
}

pub fn find(
    reader: &mut Reader,
    query: &str,
    backwards: bool,
    window: &mut Window,
    cx: &mut Context<Reader>,
) {
    #[cfg(target_os = "macos")]
    {
        let Some(host) = reader.web.as_ref() else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        super::web_mac::find(host.clip.webview(), query, backwards, move |found| {
            let _ = tx.try_send(found);
        });
        cx.spawn_in(window, async move |_, _| {
            let _ = rx.recv().await;
        })
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (reader, query, backwards, window, cx);
}
