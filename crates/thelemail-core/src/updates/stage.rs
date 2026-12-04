use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub fn root() -> PathBuf {
    crate::paths::data_root().join("updates")
}

pub struct Staging {
    dir: PathBuf,
    kept: bool,
}

impl Staging {
    pub fn create(root: &Path) -> io::Result<Self> {
        prepare_root(root)?;
        let dir = root.join(uuid::Uuid::new_v4().to_string());
        private_dir(&dir)?;
        Ok(Self { dir, kept: false })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.dir.join(name);
        let mut file = exclusive().open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(path)
    }

    pub fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

pub fn sweep(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let staged = entry
            .file_name()
            .to_str()
            .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok());
        if staged && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

pub fn digest(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn digest_file(path: &Path) -> io::Result<String> {
    digest(File::open(path)?)
}

#[cfg(unix)]
fn exclusive() -> OpenOptions {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    options
}

#[cfg(windows)]
fn exclusive() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    options
}

#[cfg(unix)]
fn prepare_root(root: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if let Some(parent) = root.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(root) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    let meta = std::fs::symlink_metadata(root)?;
    if !meta.is_dir() {
        return Err(io::Error::other("the update directory is not a directory"));
    }
    owned(&meta)?;
    std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700))
}

#[cfg(unix)]
fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    std::fs::DirBuilder::new().mode(0o700).create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.mode() & 0o777 != 0o700 {
        let _ = std::fs::remove_dir_all(dir);
        return Err(io::Error::other("the staging directory is not private"));
    }
    owned(&meta)
}

#[cfg(unix)]
fn owned(meta: &std::fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    if meta.uid() == unsafe { libc::geteuid() } {
        Ok(())
    } else {
        Err(io::Error::other(
            "the update directory belongs to another user",
        ))
    }
}

#[cfg(windows)]
fn prepare_root(root: &Path) -> io::Result<()> {
    std::fs::create_dir_all(root)?;
    if std::fs::symlink_metadata(root)?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::other("the update directory is not a directory"))
    }
}

#[cfg(windows)]
fn private_dir(dir: &Path) -> io::Result<()> {
    owner_only::create_dir(dir)
}

#[cfg(windows)]
mod owner_only {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    fn user_sid() -> io::Result<String> {
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
            let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut text: *mut u16 = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            Ok(sid)
        }
    }

    pub fn create_dir(dir: &Path) -> io::Result<()> {
        let sid = user_sid()?;
        let sddl = wide(std::ffi::OsStr::new(&format!("D:P(A;OICI;FA;;;{sid})")));
        let path = wide(dir.as_os_str());
        unsafe {
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(path.as_ptr(), &attrs);
            let result = if created == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            };
            LocalFree(descriptor);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_staging_directory_is_fresh_and_removed_when_dropped() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let first = Staging::create(&root).expect("stage");
        let second = Staging::create(&root).expect("stage");
        assert_ne!(first.dir(), second.dir());
        let dir = first.dir().to_path_buf();
        first.write("artefact", b"bytes").expect("write");
        drop(first);
        assert!(!dir.exists());
        assert!(second.dir().exists());
    }

    #[test]
    fn a_staged_file_is_created_exclusively() {
        let base = tempfile::tempdir().expect("tempdir");
        let staging = Staging::create(&base.path().join("updates")).expect("stage");
        let path = staging.write("artefact", b"one").expect("write");
        assert_eq!(
            staging.write("artefact", b"two").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(path).expect("read"), b"one");
    }

    #[test]
    fn a_kept_directory_survives_until_the_next_sweep_and_only_staging_is_swept() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let staging = Staging::create(&root).expect("stage");
        let dir = staging.dir().to_path_buf();
        staging.keep();
        assert!(dir.exists());
        let other = root.join("not-staging");
        std::fs::create_dir(&other).expect("other");
        sweep(&root);
        assert!(!dir.exists());
        assert!(other.exists());
    }

    #[test]
    fn the_digest_of_a_staged_file_tracks_its_bytes() {
        let base = tempfile::tempdir().expect("tempdir");
        let staging = Staging::create(&base.path().join("updates")).expect("stage");
        let path = staging.write("artefact", b"bytes").expect("write");
        let before = digest_file(&path).expect("digest");
        assert_eq!(before, hex::encode(Sha256::digest(b"bytes")));
        std::fs::write(&path, b"other").expect("swap");
        assert_ne!(digest_file(&path).expect("digest"), before);
    }

    #[cfg(unix)]
    #[test]
    fn staging_is_private_to_the_user() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        std::fs::create_dir(&root).expect("root");
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).expect("chmod");
        let staging = Staging::create(&root).expect("stage");
        let mode = |p: &Path| std::fs::metadata(p).expect("meta").mode() & 0o777;
        assert_eq!(mode(&root), 0o700);
        assert_eq!(mode(staging.dir()), 0o700);
        let file = staging.write("artefact", b"x").expect("write");
        assert_eq!(mode(&file), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_root_that_is_a_symlink_is_refused() {
        let base = tempfile::tempdir().expect("tempdir");
        let elsewhere = base.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("dir");
        let root = base.path().join("updates");
        std::os::unix::fs::symlink(&elsewhere, &root).expect("link");
        assert!(Staging::create(&root).is_err());
    }
}
