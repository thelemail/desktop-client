use gpui_kit::App;
#[cfg(any(target_os = "macos", windows))]
use thelemail_ui::editor::{RichClipboard, set_rich_clipboard};

#[cfg(target_os = "macos")]
mod platform {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
    use objc2_foundation::{NSArray, NSString};

    pub fn write(html: &str, text: &str) -> bool {
        let board = NSPasteboard::generalPasteboard();
        let (html_type, text_type) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
        board.clearContents();
        let types = NSArray::from_slice(&[html_type, text_type]);
        unsafe { board.declareTypes_owner(&types, None) };
        board.setString_forType(&NSString::from_str(html), html_type)
            && board.setString_forType(&NSString::from_str(text), text_type)
    }

    pub fn read_html() -> Option<String> {
        let board = NSPasteboard::generalPasteboard();
        let html = board.stringForType(unsafe { NSPasteboardTypeHTML })?;
        Some(html.to_string())
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    fn html_format() -> u32 {
        let name: Vec<u16> = "HTML Format".encode_utf16().chain([0]).collect();
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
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

    unsafe fn set(format: u32, bytes: &[u8]) -> bool {
        let Some(memory) = (unsafe { global(bytes) }) else {
            return false;
        };
        let ok = !unsafe { SetClipboardData(format, memory) }.is_null();
        if !ok {
            unsafe { GlobalFree(memory) };
        }
        ok
    }

    pub fn write(html: &str, text: &str) -> bool {
        let format = html_format();
        if format == 0 {
            return false;
        }
        let mut html_bytes = thelemail_editor::clipboard::cf_html(html).into_bytes();
        html_bytes.push(0);
        let text_bytes: Vec<u8> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return false;
            }
            EmptyClipboard();
            let ok = set(format, &html_bytes) & set(u32::from(CF_UNICODETEXT), &text_bytes);
            CloseClipboard();
            ok
        }
    }

    pub fn read_html() -> Option<String> {
        let format = html_format();
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) } == 0 {
            return None;
        }
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(format);
            let bytes = if handle.is_null() {
                None
            } else {
                let size = GlobalSize(handle);
                let data = GlobalLock(handle);
                if data.is_null() {
                    None
                } else {
                    let bytes = std::slice::from_raw_parts(data.cast::<u8>(), size).to_vec();
                    GlobalUnlock(handle);
                    Some(bytes)
                }
            };
            CloseClipboard();
            thelemail_editor::clipboard::cf_html_fragment(&bytes?)
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
struct Native;

#[cfg(any(target_os = "macos", windows))]
impl RichClipboard for Native {
    fn write(&self, html: &str, text: &str) -> bool {
        platform::write(html, text)
    }

    fn read_html(&self) -> Option<String> {
        platform::read_html()
    }
}

#[cfg(target_os = "macos")]
fn discard_marked_text() {
    if let Some(mtm) = objc2::MainThreadMarker::new()
        && let Some(context) = objc2_app_kit::NSTextInputContext::currentInputContext(mtm)
    {
        context.discardMarkedText();
    }
}

pub fn init(cx: &mut App) {
    #[cfg(target_os = "macos")]
    thelemail_ui::editor::set_text_input_reset(cx, discard_marked_text);
    #[cfg(any(target_os = "macos", windows))]
    set_rich_clipboard(cx, Native);
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = cx;
}
