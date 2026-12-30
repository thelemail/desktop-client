use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Window};

pub const CLIPBOARD_LIFETIME: Duration = Duration::from_secs(60);

#[cfg(target_os = "macos")]
mod platform {
    use objc2::rc::Retained;
    use objc2::{AnyThread as _, MainThreadMarker};
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardTypeString, NSPrintInfo, NSView, NSWindow, NSWindowSharingType,
    };
    use objc2_foundation::{NSArray, NSData, NSString};
    use objc2_pdf_kit::{PDFDocument, PDFPrintScalingMode};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    const CONCEALED: &str = "org.nspasteboard.ConcealedType";

    pub fn ns_window(window: &gpui_kit::Window) -> Option<Retained<NSWindow>> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };
        let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
        view.window()
    }

    pub struct Excluded {
        window: Retained<NSWindow>,
        previous: NSWindowSharingType,
    }

    impl Excluded {
        pub fn new(window: &gpui_kit::Window) -> Option<Self> {
            let window = ns_window(window)?;
            let previous = window.sharingType();
            window.setSharingType(NSWindowSharingType::None);
            Some(Self { window, previous })
        }
    }

    impl Drop for Excluded {
        fn drop(&mut self) {
            self.window.setSharingType(self.previous);
        }
    }

    pub fn copy(text: &str) -> Option<i64> {
        let board = NSPasteboard::generalPasteboard();
        let string = unsafe { NSPasteboardTypeString };
        let concealed = NSString::from_str(CONCEALED);
        board.clearContents();
        let types = NSArray::from_slice(&[string, &*concealed]);
        unsafe { board.declareTypes_owner(&types, None) };
        if !board.setString_forType(&NSString::from_str(text), string) {
            return None;
        }
        board.setData_forType(Some(&NSData::new()), &concealed);
        Some(board.changeCount() as i64)
    }

    pub fn clear_if_unchanged(stamp: i64) -> bool {
        let board = NSPasteboard::generalPasteboard();
        if board.changeCount() as i64 != stamp {
            return false;
        }
        board.clearContents();
        true
    }

    pub fn print_pdf(window: &gpui_kit::Window, bytes: &[u8]) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let Some(parent) = ns_window(window) else {
            return false;
        };
        let data = NSData::with_bytes(bytes);
        let Some(document) = (unsafe { PDFDocument::initWithData(PDFDocument::alloc(), &data) })
        else {
            return false;
        };
        let info = NSPrintInfo::sharedPrintInfo();
        let Some(operation) = (unsafe {
            document.printOperationForPrintInfo_scalingMode_autoRotate(
                Some(&info),
                PDFPrintScalingMode::PageScaleDownToFit,
                true,
                mtm,
            )
        }) else {
            return false;
        };
        operation.setShowsPrintPanel(true);
        unsafe {
            operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
                &parent,
                None,
                None,
                std::ptr::null_mut(),
            );
        }
        if let Some(sheet) = parent.attachedSheet() {
            sheet.setSharingType(NSWindowSharingType::None);
        }
        true
    }
}

#[cfg(windows)]
mod platform {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };

    fn hwnd(window: &gpui_kit::Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return None;
        };
        Some(win32.hwnd.get() as HWND)
    }

    pub struct Excluded {
        hwnd: HWND,
    }

    impl Excluded {
        pub fn new(window: &gpui_kit::Window) -> Option<Self> {
            let hwnd = hwnd(window)?;
            (unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } != 0)
                .then_some(Self { hwnd })
        }
    }

    impl Drop for Excluded {
        fn drop(&mut self) {
            unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) };
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn global(bytes: &[u8]) -> Option<*mut core::ffi::c_void> {
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) };
        if memory.is_null() {
            return None;
        }
        let target = unsafe { GlobalLock(memory) };
        if target.is_null() {
            unsafe { GlobalFree(memory) };
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            GlobalUnlock(memory);
        }
        Some(memory)
    }

    pub fn copy(text: &str) -> Option<i64> {
        let mut units = wide(text);
        let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        units.iter_mut().for_each(|u| *u = 0);
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            EmptyClipboard();
            let mut ok = false;
            if let Some(memory) = global(&bytes) {
                ok = !SetClipboardData(u32::from(CF_UNICODETEXT), memory).is_null();
                if !ok {
                    GlobalFree(memory);
                }
            }
            let name = wide("ExcludeClipboardContentFromMonitorProcessing");
            let format = RegisterClipboardFormatW(name.as_ptr());
            if ok
                && format != 0
                && let Some(marker) = global(&[0])
                && SetClipboardData(format, marker).is_null()
            {
                GlobalFree(marker);
            }
            CloseClipboard();
            ok.then(|| i64::from(GetClipboardSequenceNumber()))
        }
    }

    pub fn clear_if_unchanged(stamp: i64) -> bool {
        unsafe {
            if i64::from(GetClipboardSequenceNumber()) != stamp {
                return false;
            }
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            EmptyClipboard();
            CloseClipboard();
        }
        true
    }

    pub fn print_pdf(_window: &gpui_kit::Window, _bytes: &[u8]) -> bool {
        false
    }
}

pub const CAN_PRINT: bool = cfg!(target_os = "macos");

struct Holds<K, V> {
    held: Vec<(K, usize, V)>,
}

impl<K: PartialEq, V> Holds<K, V> {
    const fn new() -> Self {
        Self { held: Vec::new() }
    }

    fn take(&mut self, key: K, first: impl FnOnce() -> V) {
        match self.held.iter_mut().find(|(held, ..)| *held == key) {
            Some((_, count, _)) => *count += 1,
            None => self.held.push((key, 1, first())),
        }
    }

    fn release(&mut self, key: &K) -> Option<V> {
        let at = self.held.iter().position(|(held, ..)| held == key)?;
        self.held[at].1 -= 1;
        (self.held[at].1 == 0).then(|| self.held.swap_remove(at).2)
    }
}

thread_local! {
    static EXCLUDED: RefCell<Holds<AnyWindowHandle, Option<platform::Excluded>>> =
        const { RefCell::new(Holds::new()) };
}

pub struct CaptureGuard {
    window: AnyWindowHandle,
}

impl CaptureGuard {
    pub fn new(window: &Window) -> Self {
        let handle = window.window_handle();
        EXCLUDED.with_borrow_mut(|holds| {
            holds.take(handle, || {
                let excluded = platform::Excluded::new(window);
                if excluded.is_none() {
                    tracing::warn!("secure: the window could not be excluded from capture");
                }
                excluded
            });
        });
        Self { window: handle }
    }
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        let last = EXCLUDED
            .try_with(|holds| holds.borrow_mut().release(&self.window))
            .ok()
            .flatten();
        drop(last);
    }
}

pub fn copy_secret(text: &str, cx: &mut App) -> bool {
    let Some(stamp) = platform::copy(text) else {
        return false;
    };
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(CLIPBOARD_LIFETIME).await;
        let _ = cx.update(|_| platform::clear_if_unchanged(stamp));
    })
    .detach();
    true
}

pub fn print_pdf(window: &Window, bytes: &[u8]) -> bool {
    platform::print_pdf(window, bytes)
}

pub fn default_directory() -> PathBuf {
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(home)
        .map(PathBuf::from)
        .map(|home| home.join("Downloads"))
        .filter(|dir| dir.is_dir())
        .unwrap_or_default()
}

pub fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    #[cfg(unix)]
    if let Some(folder) = path.parent()
        && let Err(err) = std::fs::File::open(folder).and_then(|f| f.sync_all())
    {
        tracing::warn!("secure: the folder could not be synced: {err}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Holds;

    #[test]
    fn a_window_stays_excluded_until_its_last_hold_is_released() {
        let mut holds = Holds::new();
        let mut made = 0;
        for _ in 0..2 {
            holds.take("main", || {
                made += 1;
                "excluded"
            });
        }
        holds.take("other", || "excluded");
        assert_eq!(made, 1);
        assert_eq!(holds.release(&"main"), None);
        assert_eq!(holds.release(&"other"), Some("excluded"));
        assert_eq!(holds.release(&"main"), Some("excluded"));
        assert_eq!(holds.release(&"main"), None);
    }
}
