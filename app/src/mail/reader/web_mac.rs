use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use gpui_kit::{Bounds, Pixels};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSEvent, NSEventMask, NSEventType, NSImage, NSView,
};
use objc2_foundation::{NSDictionary, NSError, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKFindConfiguration, WKFindResult, WKWebView,
};

const RULES_ID: &str = "thelemail-body-v2";

const RULES: &str = r#"[{"trigger":{"url-filter":".*","resource-type":["image","style-sheet","script","font","raw","svg-document","media","ping","fetch","websocket","other"]},"action":{"type":"block"}},{"trigger":{"url-filter":"^thelemail-body:"},"action":{"type":"ignore-previous-rules"}},{"trigger":{"url-filter":"^data:"},"action":{"type":"ignore-previous-rules"}}]"#;

type Waiter = Box<dyn FnOnce(bool)>;

thread_local! {
    static COMPILED: RefCell<Option<Retained<WKContentRuleList>>> = const { RefCell::new(None) };
    static WAITING: RefCell<Vec<Waiter>> = RefCell::new(Vec::new());
    static COMPILING: Cell<bool> = const { Cell::new(false) };
}

pub fn rules_ready() -> bool {
    COMPILED.with(|c| c.borrow().is_some())
}

pub fn with_rules(done: impl FnOnce(bool) + 'static) {
    if COMPILED.with(|c| c.borrow().is_some()) {
        done(true);
        return;
    }
    WAITING.with(|w| w.borrow_mut().push(Box::new(done)));
    if COMPILING.replace(true) {
        return;
    }
    let finish = |list: Option<Retained<WKContentRuleList>>| {
        let ok = list.is_some();
        COMPILED.with(|c| *c.borrow_mut() = list);
        COMPILING.set(false);
        for waiter in WAITING.with(|w| std::mem::take(&mut *w.borrow_mut())) {
            waiter(ok);
        }
    };
    let Some(mtm) = MainThreadMarker::new() else {
        finish(None);
        return;
    };
    let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
        finish(None);
        return;
    };
    let block = RcBlock::new(move |list: *mut WKContentRuleList, _: *mut NSError| {
        let list = unsafe { Retained::retain(list) };
        if list.is_none() {
            tracing::warn!("reader: the body content rule list did not compile");
        }
        finish(list);
    });
    unsafe {
        store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
            Some(&NSString::from_str(RULES_ID)),
            Some(&NSString::from_str(RULES)),
            Some(&block),
        );
    }
}

pub fn attach_rules(webview: &WKWebView) -> bool {
    COMPILED.with(|c| {
        let Some(list) = c.borrow().clone() else {
            return false;
        };
        unsafe {
            webview
                .configuration()
                .userContentController()
                .addContentRuleList(&list);
        }
        true
    })
}

pub struct Clip {
    container: Retained<NSView>,
    webview: Retained<WKWebView>,
    placed: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

impl Clip {
    pub fn new(webview: Retained<WKWebView>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let parent = unsafe { webview.superview() }?;
        let container = NSView::new(mtm);
        container.setWantsLayer(true);
        container.setClipsToBounds(true);
        container.setHidden(true);
        webview.removeFromSuperview();
        parent.addSubview(&container);
        container.addSubview(&webview);
        webview.setHidden(false);
        Some(Self {
            container,
            webview,
            placed: Cell::new(None),
        })
    }

    pub fn place(&self, document: Bounds<Pixels>, visible: Bounds<Pixels>) {
        if self.placed.get() == Some((document, visible)) && !self.container.isHidden() {
            return;
        }
        self.placed.set(Some((document, visible)));
        let Some(parent) = (unsafe { self.container.superview() }) else {
            return;
        };
        let parent_height = parent.frame().size.height;
        let (vx, vy) = (f64::from(visible.origin.x), f64::from(visible.origin.y));
        let (vw, vh) = (
            f64::from(visible.size.width),
            f64::from(visible.size.height),
        );
        let outer_y = if parent.isFlipped() {
            vy
        } else {
            parent_height - vy - vh
        };
        self.container.setFrame(rect(vx, outer_y, vw, vh));
        let (dx, dy) = (
            f64::from(document.origin.x) - vx,
            f64::from(document.origin.y) - vy,
        );
        let (dw, dh) = (
            f64::from(document.size.width),
            f64::from(document.size.height),
        );
        let inner_y = if self.container.isFlipped() {
            dy
        } else {
            vh - dy - dh
        };
        self.webview.setFrame(rect(dx, inner_y, dw, dh));
        self.container.setHidden(false);
    }

    pub fn hide(&self) {
        self.container.setHidden(true);
    }

    pub fn hidden(&self) -> bool {
        self.container.isHidden()
    }

    pub fn webview(&self) -> &WKWebView {
        &self.webview
    }

    pub fn window_contains(&self, x: f64, y_from_top: f64) -> Option<(f64, f64)> {
        if self.container.isHidden() {
            return None;
        }
        let (document, visible) = self.placed.get()?;
        let inside = x >= f64::from(visible.origin.x)
            && x < f64::from(visible.origin.x + visible.size.width)
            && y_from_top >= f64::from(visible.origin.y)
            && y_from_top < f64::from(visible.origin.y + visible.size.height);
        inside.then(|| {
            (
                x - f64::from(document.origin.x),
                y_from_top - f64::from(document.origin.y),
            )
        })
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        self.webview.removeFromSuperview();
        self.container.removeFromSuperview();
    }
}

pub type Pixels32 = (u32, u32, Vec<u8>);

fn decode_png(bytes: &[u8]) -> Option<Pixels32> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    match info.color_type {
        png::ColorType::Rgba => {
            for px in buf[..info.buffer_size()].as_chunks::<4>().0 {
                bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
        png::ColorType::Rgb => {
            for px in buf[..info.buffer_size()].as_chunks::<3>().0 {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        _ => return None,
    }
    Some((w, h, bgra))
}

fn image_pixels(image: &NSImage) -> Option<Pixels32> {
    let tiff = image.TIFFRepresentation()?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff)?;
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    decode_png(&png.to_vec())
}

pub fn snapshot(webview: &WKWebView, done: impl FnOnce(Option<Pixels32>) + 'static) {
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        let pixels = unsafe { image.as_ref() }.and_then(image_pixels);
        if let Some(done) = done.take() {
            done(pixels);
        }
    });
    unsafe { webview.takeSnapshotWithConfiguration_completionHandler(None, &block) };
}

pub fn find(webview: &WKWebView, query: &str, backwards: bool, done: impl FnOnce(bool) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        done(false);
        return;
    };
    let config = unsafe { WKFindConfiguration::new(mtm) };
    unsafe {
        config.setBackwards(backwards);
        config.setCaseSensitive(false);
        config.setWraps(false);
    }
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |result: NonNull<WKFindResult>| {
        let found = unsafe { result.as_ref().matchFound() };
        if let Some(done) = done.take() {
            done(found);
        }
    });
    unsafe {
        webview.findString_withConfiguration_completionHandler(
            &NSString::from_str(query),
            Some(&config),
            &block,
        );
    }
}

pub enum Pointer {
    Moved(f64, f64),
    Scrolled(f64),
}

pub struct Monitor {
    token: Option<Retained<AnyObject>>,
}

impl Monitor {
    pub fn new(clip: Rc<Clip>, events: async_channel::Sender<Pointer>) -> Self {
        let mask = NSEventMask::MouseMoved | NSEventMask::ScrollWheel;
        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            let raw = event.as_ptr();
            let event = unsafe { event.as_ref() };
            let Some(view) = (unsafe { clip.container.superview() }) else {
                return raw;
            };
            let Some(window) = view.window() else {
                return raw;
            };
            if event.windowNumber() != window.windowNumber() {
                return raw;
            }
            let location = event.locationInWindow();
            let local = view.convertPoint_fromView(location, None);
            let y = if view.isFlipped() {
                local.y
            } else {
                view.frame().size.height - local.y
            };
            let Some((x, y)) = clip.window_contains(local.x, y) else {
                return raw;
            };
            match event.r#type() {
                NSEventType::MouseMoved => {
                    let _ = events.try_send(Pointer::Moved(x, y));
                    raw
                }
                NSEventType::ScrollWheel => {
                    let scale = if event.hasPreciseScrollingDeltas() {
                        1.0
                    } else {
                        16.0
                    };
                    let _ = events.try_send(Pointer::Scrolled(event.scrollingDeltaY() * scale));
                    std::ptr::null_mut()
                }
                _ => raw,
            }
        });
        let token = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
        Self { token }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            unsafe { NSEvent::removeMonitor(&token) };
        }
    }
}
