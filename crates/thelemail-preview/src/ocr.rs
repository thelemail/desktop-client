use std::ffi::{CString, c_char, c_int, c_uchar, c_void};
use std::path::PathBuf;

use libloading::{Library, Symbol};

#[cfg(target_os = "macos")]
const SHIM: &str = "libthelemail_ocr.dylib";
#[cfg(windows)]
const SHIM: &str = "thelemail_ocr.dll";
#[cfg(not(any(target_os = "macos", windows)))]
const SHIM: &str = "libthelemail_ocr.so";

type Add = unsafe extern "C" fn(*const c_char, *const c_uchar, usize) -> c_int;
type Open = unsafe extern "C" fn(*const c_char) -> *mut c_void;
type Read = unsafe extern "C" fn(
    *mut c_void,
    *const c_uchar,
    c_int,
    c_int,
    c_int,
    *mut *mut c_char,
    *mut c_int,
) -> c_int;
type Free = unsafe extern "C" fn(*mut c_char);
type Close = unsafe extern "C" fn(*mut c_void);

pub struct Gray {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub dpi: f64,
}

pub struct Engine {
    library: Library,
    handle: *mut c_void,
}

fn candidates() -> Vec<PathBuf> {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
    else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        paths.push(dir.join("../Frameworks").join(SHIM));
    }
    paths.push(dir.join(SHIM));
    paths
}

fn load() -> Option<Library> {
    candidates()
        .into_iter()
        .filter(|p| p.is_file())
        .find_map(|p| unsafe { Library::new(p) }.ok())
}

impl Engine {
    pub fn start(data: &[(&str, Vec<u8>)], langs: &str) -> Option<Self> {
        let library = load()?;
        let langs = CString::new(langs).ok()?;
        let handle = unsafe {
            let add: Symbol<Add> = library.get(b"thelemail_ocr_add\0").ok()?;
            let open: Symbol<Open> = library.get(b"thelemail_ocr_open\0").ok()?;
            library.get::<Read>(b"thelemail_ocr_read\0").ok()?;
            library.get::<Free>(b"thelemail_ocr_free\0").ok()?;
            library.get::<Close>(b"thelemail_ocr_close\0").ok()?;
            for (lang, bytes) in data {
                let lang = CString::new(*lang).ok()?;
                if add(lang.as_ptr(), bytes.as_ptr(), bytes.len()) != 0 {
                    return None;
                }
            }
            open(langs.as_ptr())
        };
        if handle.is_null() {
            return None;
        }
        Some(Self { library, handle })
    }

    pub fn read(&self, image: &Gray) -> Option<(String, u32)> {
        let width = c_int::try_from(image.width).ok()?;
        let height = c_int::try_from(image.height).ok()?;
        if image.pixels.len() != image.width as usize * image.height as usize {
            return None;
        }
        let dpi = image.dpi.round().clamp(1.0, 2400.0) as c_int;
        let mut text: *mut c_char = std::ptr::null_mut();
        let mut confidence: c_int = 0;
        unsafe {
            let read: Symbol<Read> = self.library.get(b"thelemail_ocr_read\0").ok()?;
            let free: Symbol<Free> = self.library.get(b"thelemail_ocr_free\0").ok()?;
            if read(
                self.handle,
                image.pixels.as_ptr(),
                width,
                height,
                dpi,
                &mut text,
                &mut confidence,
            ) != 0
                || text.is_null()
            {
                return None;
            }
            let out = std::ffi::CStr::from_ptr(text)
                .to_string_lossy()
                .into_owned();
            free(text);
            Some((out, confidence.clamp(0, 100) as u32))
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe {
            if let Ok(close) = self.library.get::<Close>(b"thelemail_ocr_close\0") {
                close(self.handle);
            }
        }
    }
}
