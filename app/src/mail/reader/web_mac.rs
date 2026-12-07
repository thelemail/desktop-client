use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use gpui_kit::{Bounds, Pixels};
use objc2::AnyThread as _;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSEvent, NSEventMask, NSEventType, NSImage, NSView,
};
use objc2_foundation::{NSError, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKFindConfiguration, WKFindResult,
    WKSnapshotConfiguration, WKWebView,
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
        self.release_keyboard();
        self.container.setHidden(true);
    }

    pub fn release_keyboard(&self) {
        let Some(host) = (unsafe { self.container.superview() }) else {
            return;
        };
        let Some(window) = host.window() else {
            return;
        };
        let holds = window
            .firstResponder()
            .and_then(|responder| responder.downcast::<NSView>().ok())
            .is_some_and(|view| view.isDescendantOf(&self.container));
        if holds {
            window.makeFirstResponder(Some(&host));
        }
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

fn image_pixels(image: &NSImage) -> Option<Pixels32> {
    let cg =
        unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &cg);
    if rep.isPlanar() || rep.bitsPerSample() != 8 {
        return None;
    }
    let spp = usize::try_from(rep.samplesPerPixel()).ok()?;
    let bpp = usize::try_from(rep.bitsPerPixel()).ok()? / 8;
    if !(3..=4).contains(&spp) || bpp < spp {
        return None;
    }
    let w = usize::try_from(rep.pixelsWide()).ok()?;
    let h = usize::try_from(rep.pixelsHigh()).ok()?;
    let stride = usize::try_from(rep.bytesPerRow()).ok()?;
    let data = rep.bitmapData();
    if data.is_null() || w == 0 || h == 0 || stride < w * bpp {
        return None;
    }
    let format = rep.bitmapFormat();
    let first = format.contains(NSBitmapFormat::AlphaFirst);
    let little = format.contains(NSBitmapFormat::ThirtyTwoBitLittleEndian);
    let order = channel_order(spp == 4, first, little);
    let bytes = unsafe { std::slice::from_raw_parts(data, stride * h) };
    Some((w as u32, h as u32, to_bgra(bytes, w, h, stride, bpp, order)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Order {
    r: usize,
    g: usize,
    b: usize,
    a: Option<usize>,
}

fn channel_order(alpha: bool, first: bool, little: bool) -> Order {
    let logical = match (alpha, first) {
        (true, true) => [Some(1), Some(2), Some(3), Some(0)],
        (true, false) => [Some(0), Some(1), Some(2), Some(3)],
        (false, true) => [Some(1), Some(2), Some(3), None],
        (false, false) => [Some(0), Some(1), Some(2), None],
    };
    let at = |i: Option<usize>| i.map(|i| if little && alpha { 3 - i } else { i });
    Order {
        r: at(logical[0]).unwrap_or(0),
        g: at(logical[1]).unwrap_or(1),
        b: at(logical[2]).unwrap_or(2),
        a: at(logical[3]),
    }
}

fn to_bgra(bytes: &[u8], w: usize, h: usize, stride: usize, bpp: usize, order: Order) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for row in bytes.chunks(stride).take(h) {
        for px in row[..w * bpp].chunks_exact(bpp) {
            out.extend_from_slice(&[
                px[order.b],
                px[order.g],
                px[order.r],
                order.a.map_or(255, |a| px[a]),
            ]);
        }
    }
    out
}

pub fn snapshot(webview: &WKWebView, area: NSRect, done: impl FnOnce(Option<Pixels32>) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        done(None);
        return;
    };
    let config = unsafe { WKSnapshotConfiguration::new(mtm) };
    unsafe { config.setRect(area) };
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
        let pixels = unsafe { image.as_ref() }.and_then(image_pixels);
        if let Some(done) = done.take() {
            done(pixels);
        }
    });
    unsafe { webview.takeSnapshotWithConfiguration_completionHandler(Some(&config), &block) };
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
    Pressed,
}

pub struct Monitor {
    token: Option<Retained<AnyObject>>,
}

impl Monitor {
    pub fn new(clip: Rc<Clip>, events: async_channel::Sender<Pointer>) -> Self {
        let mask = NSEventMask::MouseMoved
            | NSEventMask::ScrollWheel
            | NSEventMask::LeftMouseDown
            | NSEventMask::RightMouseDown
            | NSEventMask::OtherMouseDown;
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
                if matches!(
                    event.r#type(),
                    NSEventType::LeftMouseDown
                        | NSEventType::RightMouseDown
                        | NSEventType::OtherMouseDown
                ) {
                    clip.release_keyboard();
                }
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
                NSEventType::LeftMouseDown
                | NSEventType::RightMouseDown
                | NSEventType::OtherMouseDown => {
                    let _ = events.try_send(Pointer::Pressed);
                    raw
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn little_endian_alpha_first_is_bgra_in_memory() {
        let order = channel_order(true, true, true);
        assert_eq!(
            order,
            Order {
                r: 2,
                g: 1,
                b: 0,
                a: Some(3)
            }
        );
        let px = [10u8, 20, 30, 255];
        assert_eq!(to_bgra(&px, 1, 1, 4, 4, order), vec![10, 20, 30, 255]);
    }

    #[test]
    fn big_endian_alpha_last_is_rgba_in_memory() {
        let order = channel_order(true, false, false);
        let px = [30u8, 20, 10, 128];
        assert_eq!(to_bgra(&px, 1, 1, 4, 4, order), vec![10, 20, 30, 128]);
    }

    #[test]
    fn padded_rows_are_skipped() {
        let order = channel_order(false, false, false);
        let rows = [1u8, 2, 3, 0, 0, 0, 4, 5, 6, 0, 0, 0];
        assert_eq!(
            to_bgra(&rows, 1, 2, 6, 3, order),
            vec![3, 2, 1, 255, 6, 5, 4, 255]
        );
    }
}
