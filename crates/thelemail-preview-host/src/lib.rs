mod launch;
mod session;

pub use session::{Event, Session};

use std::io;
use std::path::PathBuf;

pub const HELPER: &str = "thelemail-preview";

pub fn helper_path() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let path = exe.with_file_name(format!("{HELPER}{}", std::env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}
