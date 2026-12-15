mod extract;
mod launch;
mod scan;
mod session;

pub use extract::{Extraction, extract};
pub use scan::{Scan, ScanError, TESSDATA, TessdataError, tessdata};
pub use session::{Event, Session};
pub use thelemail_preview_proto::{OCR_LANGS, OcrPage};

use std::path::PathBuf;

pub const HELPER: &str = "thelemail-preview";

pub fn helper_path() -> PathBuf {
    let name = format!("{HELPER}{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .map(|exe| exe.with_file_name(&name))
        .unwrap_or_else(|_| PathBuf::from(name))
}
