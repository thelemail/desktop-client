use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

pub fn save(target: &Path, payload: &[u8]) -> io::Result<()> {
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no folder"))?;
    let part = dir.join(format!(".thelemail-{:016x}.part", rand::random::<u64>()));
    let written = write_part(&part, payload).and_then(|()| fs::rename(&part, target));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

fn write_part(part: &Path, payload: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(part)?;
    file.write_all(payload)?;
    file.sync_all()?;
    drop(file);
    platform::mark(part)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::CString;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub const ATTRIBUTE: &str = "com.apple.quarantine";

    pub fn value() -> String {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("0083;{secs:08x};Thelemail;")
    }

    pub fn mark(path: &Path) -> io::Result<()> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let name = CString::new(ATTRIBUTE)?;
        let value = value();
        let rc = unsafe {
            libc::setxattr(
                path.as_ptr(),
                name.as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::OsString;
    use std::io;
    use std::path::{Path, PathBuf};

    pub const ZONE: &str = "[ZoneTransfer]\r\nZoneId=3\r\n";

    pub fn stream(path: &Path) -> PathBuf {
        let mut name = OsString::from(path.as_os_str());
        name.push(":Zone.Identifier");
        PathBuf::from(name)
    }

    pub fn mark(path: &Path) -> io::Result<()> {
        std::fs::write(stream(path), ZONE)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use std::io;
    use std::path::Path;

    pub fn mark(_path: &Path) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .expect("dir")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part"))
            .collect()
    }

    #[test]
    fn a_save_writes_the_payload_and_replaces_an_existing_file() {
        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("report.pdf");
        fs::write(&target, b"old").expect("old");
        save(&target, b"new bytes").expect("save");
        assert_eq!(fs::read(&target).expect("read"), b"new bytes");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn a_failed_save_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("missing").join("report.pdf");
        assert!(save(&target, b"x").is_err());
        assert!(leftovers(dir.path()).is_empty());
        assert!(save(Path::new("report.pdf"), b"x").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn saved_files_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("a.txt");
        save(&target, b"x").expect("save");
        let mode = fs::metadata(&target).expect("meta").permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn saved_files_carry_the_quarantine_mark() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("a.command");
        save(&target, b"echo hi").expect("save");

        let path = CString::new(target.as_os_str().as_bytes()).expect("path");
        let name = CString::new(platform::ATTRIBUTE).expect("name");
        let mut buf = vec![0u8; 256];
        let len = unsafe {
            libc::getxattr(
                path.as_ptr(),
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                0,
            )
        };
        assert!(len > 0, "quarantine attribute missing");
        let value = String::from_utf8_lossy(&buf[..len as usize]).into_owned();
        assert!(value.starts_with("0083;"), "{value}");
        assert!(value.ends_with(";Thelemail;"), "{value}");
    }

    #[cfg(windows)]
    #[test]
    fn saved_files_carry_the_internet_zone_mark() {
        let dir = tempfile::tempdir().expect("dir");
        let target = dir.path().join("a.exe");
        save(&target, b"MZ").expect("save");
        let zone = fs::read_to_string(platform::stream(&target)).expect("zone stream");
        assert_eq!(zone, platform::ZONE);
    }
}
