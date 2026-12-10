use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::stage::{self, Staging};
use super::{UpdateError, check_version};

const PRODUCT_NAME: &str = "Thelemail";
const UNINSTALLER: &str = "uninstall.exe";
const INSTALLER: &str = "Thelemail-setup.exe";
const INSTALLER_ARGS: &str = "/P /UPDATE /R";

pub struct Staged {
    file: File,
    staging: Staging,
    path: PathBuf,
    sha256: String,
}

pub fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    dir.join(UNINSTALLER).is_file().then(|| dir.to_path_buf())
}

pub fn preflight() -> Result<(), UpdateError> {
    Ok(())
}

pub fn location_problem(_installed: &Path) -> Option<&'static str> {
    None
}

pub fn stage(
    installer: &[u8],
    sha256: &str,
    expected: &str,
    current: &str,
) -> Result<Staged, UpdateError> {
    stage_in(&stage::root(), installer, sha256, expected, current)
}

fn stage_in(
    root: &Path,
    installer: &[u8],
    sha256: &str,
    expected: &str,
    current: &str,
) -> Result<Staged, UpdateError> {
    let staging = Staging::create(root).map_err(|e| UpdateError::new("install", e))?;
    let path = staging
        .write(INSTALLER, installer)
        .map_err(|e| UpdateError::new("install", e))?;
    let mut file = locked(&path).map_err(|e| UpdateError::new("install", e))?;
    let mut held = Vec::with_capacity(installer.len());
    file.read_to_end(&mut held)
        .map_err(|e| UpdateError::new("install", e))?;
    if stage::digest(held.as_slice()).map_err(|e| UpdateError::new("install", e))? != sha256 {
        return Err(UpdateError::new(
            "verify",
            "the staged installer changed after it was verified",
        ));
    }
    verify_installer(&held, expected, current)?;
    Ok(Staged {
        staging,
        path,
        file,
        sha256: sha256.to_owned(),
    })
}

pub fn finish(mut staged: Staged) -> Result<(), UpdateError> {
    recheck(&mut staged)?;
    launch(&staged.path).map_err(|e| UpdateError::new("install", e))?;
    staged.staging.keep();
    Ok(())
}

fn recheck(staged: &mut Staged) -> Result<(), UpdateError> {
    staged
        .file
        .seek(SeekFrom::Start(0))
        .map_err(|e| UpdateError::new("install", e))?;
    let now = stage::digest(&mut staged.file).map_err(|e| UpdateError::new("install", e))?;
    if now == staged.sha256 {
        Ok(())
    } else {
        Err(UpdateError::new(
            "verify",
            "the staged installer changed before launch",
        ))
    }
}

#[cfg(windows)]
fn locked(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

#[cfg(not(windows))]
fn locked(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
fn launch(installer: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    const SHOW_NORMAL: i32 = 1;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let verb = wide("open".as_ref());
    let file = wide(installer.as_os_str());
    let args = wide(INSTALLER_ARGS.as_ref());
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            std::ptr::null(),
            SHOW_NORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "the installer did not start ({})",
            result as isize
        )))
    }
}

#[cfg(not(windows))]
fn launch(_installer: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("installers run only on Windows"))
}

fn aligned(bytes: &[u8]) -> Vec<u64> {
    let mut words = vec![0u64; bytes.len().div_ceil(8)];
    for (word, chunk) in words.iter_mut().zip(bytes.chunks(8)) {
        let mut raw = [0u8; 8];
        raw[..chunk.len()].copy_from_slice(chunk);
        *word = u64::from_ne_bytes(raw);
    }
    words
}

fn installer_identity(installer: &[u8]) -> Result<(Option<String>, Option<String>), UpdateError> {
    use dataview::PodMethods;

    let words = aligned(installer);
    let image = &words.as_slice().as_bytes()[..installer.len()];
    let file = pelite::PeFile::from_bytes(image).map_err(|e| UpdateError::new("verify", e))?;
    let info = file
        .resources()
        .map_err(|e| UpdateError::new("verify", e))?
        .version_info()
        .map_err(|e| UpdateError::new("verify", e))?;
    let Some(&lang) = info.translation().first() else {
        return Err(UpdateError::new(
            "verify",
            "the installer carries no version strings",
        ));
    };
    Ok((
        info.value(lang, "ProductName"),
        info.value(lang, "ProductVersion"),
    ))
}

fn verify_installer(installer: &[u8], expected: &str, current: &str) -> Result<(), UpdateError> {
    let (product, version) = installer_identity(installer)?;
    if product.as_deref() != Some(PRODUCT_NAME) {
        return Err(UpdateError::new(
            "verify",
            "the installer is for a different product",
        ));
    }
    check_version(version.as_deref(), expected, current)
}

pub fn sweep(_installed: &Path) {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if is_leftover(name) && entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn is_leftover(name: &str) -> bool {
    name.strip_prefix(PRODUCT_NAME)
        .and_then(|rest| rest.strip_prefix('-'))
        .and_then(|rest| rest.split_once("-updater-"))
        .is_some_and(|(version, _)| semver::Version::parse(version).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &[u8] = include_bytes!("../../../../fixtures/installer/thelemail-0.13.0.exe");
    const OTHER: &[u8] = include_bytes!("../../../../fixtures/installer/other-0.13.0.exe");

    fn sha(bytes: &[u8]) -> String {
        use sha2::Digest;
        hex::encode(sha2::Sha256::digest(bytes))
    }

    fn empty(root: &Path) -> bool {
        std::fs::read_dir(root).map_or(true, |mut entries| entries.next().is_none())
    }

    #[test]
    fn the_installer_version_strings_are_read() {
        let (product, version) = installer_identity(OURS).expect("identity");
        assert_eq!(product.as_deref(), Some("Thelemail"));
        assert_eq!(version.as_deref(), Some("0.13.0"));
    }

    #[test]
    fn only_a_newer_installer_of_this_product_for_the_offered_version_passes() {
        assert!(verify_installer(OURS, "0.13.0", "0.12.0").is_ok());
        assert!(
            verify_installer(OURS, "0.14.0", "0.12.0").is_err(),
            "an old signed installer relabelled as new must be refused"
        );
        assert!(
            verify_installer(OURS, "0.13.0", "0.13.0").is_err(),
            "reinstalling the running version is not an update"
        );
        assert!(
            verify_installer(OTHER, "0.13.0", "0.12.0").is_err(),
            "another product's installer must be refused"
        );
    }

    #[test]
    fn anything_but_a_pe_installer_is_refused() {
        assert!(verify_installer(b"MZ not really", "0.13.0", "0.12.0").is_err());
        assert!(verify_installer(&OURS[..512], "0.13.0", "0.12.0").is_err());
        assert!(verify_installer(&[], "0.13.0", "0.12.0").is_err());
    }

    #[test]
    fn a_verified_installer_is_staged_privately_and_rechecked() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let mut staged = stage_in(&root, OURS, &sha(OURS), "0.13.0", "0.12.0").expect("staged");
        assert!(staged.path.starts_with(&root));
        assert_eq!(std::fs::read(&staged.path).expect("read"), OURS);
        assert!(recheck(&mut staged).is_ok());
        drop(staged);
        assert!(empty(&root));
    }

    #[test]
    fn an_installer_that_does_not_hash_to_the_manifest_is_refused() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let refused = stage_in(&root, OURS, &sha(OTHER), "0.13.0", "0.12.0")
            .err()
            .expect("refused");
        assert_eq!(refused.code, "verify");
        assert!(empty(&root));
    }

    #[test]
    fn an_older_or_foreign_installer_is_refused_and_leaves_nothing() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        assert!(stage_in(&root, OURS, &sha(OURS), "0.13.0", "0.13.0").is_err());
        assert!(stage_in(&root, OTHER, &sha(OTHER), "0.13.0", "0.12.0").is_err());
        assert!(empty(&root));
    }

    #[cfg(not(windows))]
    #[test]
    fn an_installer_changed_after_verification_is_refused_before_launch() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let mut staged = stage_in(&root, OURS, &sha(OURS), "0.13.0", "0.12.0").expect("staged");
        std::fs::write(&staged.path, OTHER).expect("swap");
        assert_eq!(recheck(&mut staged).unwrap_err().code, "verify");
    }

    #[cfg(windows)]
    #[test]
    fn a_staged_installer_cannot_be_replaced_while_it_is_held() {
        let base = tempfile::tempdir().expect("tempdir");
        let root = base.path().join("updates");
        let mut staged = stage_in(&root, OURS, &sha(OURS), "0.13.0", "0.12.0").expect("staged");
        assert!(std::fs::write(&staged.path, OTHER).is_err());
        assert!(std::fs::remove_file(&staged.path).is_err());
        assert!(recheck(&mut staged).is_ok());
    }

    #[test]
    fn only_the_tauri_updater_leftovers_are_swept() {
        assert!(is_leftover("Thelemail-0.22.0-updater-a1B2c3"));
        assert!(!is_leftover("Thelemail-notes"));
        assert!(!is_leftover("Thelemail-x-updater-a1B2c3"));
        assert!(!is_leftover("Other-0.22.0-updater-a1B2c3"));
        assert!(!is_leftover("Thelemail"));
    }
}
