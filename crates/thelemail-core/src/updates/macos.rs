use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::stage::{self, Staging};
use super::{UpdateError, check_version};

const BUNDLE_ID: &str = "com.thelemail.desktop";
const LEGACY_STAGING_PREFIX: &str = ".thelemail-update-";
const ARCHIVE: &str = "update.app.tar.gz";
const UNPACKED: &str = "bundle";

#[cfg(not(debug_assertions))]
const TEAM_ID: Option<&str> = Some(env!("APPLE_TEAM_ID"));
#[cfg(debug_assertions)]
const TEAM_ID: Option<&str> = option_env!("APPLE_TEAM_ID");

pub struct Staged {
    staging: Staging,
    app: PathBuf,
    requirement: String,
}

pub fn installed() -> Option<PathBuf> {
    std::env::current_exe().ok().as_deref().and_then(bundle_of)
}

pub fn preflight() -> Result<(), UpdateError> {
    team().map(|_| ())
}

fn team() -> Result<&'static str, UpdateError> {
    TEAM_ID.ok_or_else(|| UpdateError::new("verify", "built without a team id"))
}

pub fn stage(
    archive: &[u8],
    sha256: &str,
    expected: &str,
    current: &str,
) -> Result<Staged, UpdateError> {
    let requirement = requirement(team()?)?;
    stage_in(
        &stage::root(),
        archive,
        sha256,
        expected,
        current,
        requirement,
    )
}

pub fn finish(staged: Staged, bundle: &Path) -> Result<(), UpdateError> {
    check_signature(&staged.app, &staged.requirement)?;
    swap(&staged.app, bundle).map_err(|e| UpdateError::new("install", e))?;
    let _ = Command::new("/usr/bin/touch").arg(bundle).status();
    drop(staged.staging);
    Ok(())
}

pub fn relaunch(bundle: &Path, after: u32) -> std::io::Result<()> {
    let exe = bundle
        .join("Contents")
        .join("MacOS")
        .join(executable_name(bundle)?);
    Command::new(exe)
        .arg(crate::updates::AFTER_UPDATE_ARG)
        .arg(after.to_string())
        .spawn()
        .map(|_| ())
}

fn executable_name(bundle: &Path) -> std::io::Result<String> {
    let info: plist::Dictionary = plist::from_file(bundle.join("Contents").join("Info.plist"))
        .map_err(std::io::Error::other)?;
    info.get("CFBundleExecutable")
        .and_then(plist::Value::as_string)
        .filter(|name| !name.is_empty() && !name.contains('/'))
        .map(str::to_owned)
        .ok_or_else(|| std::io::Error::other("the bundle names no executable"))
}

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n == name);
    let is_app = bundle.extension().is_some_and(|ext| ext == "app");
    (named(macos, "MacOS") && named(contents, "Contents") && is_app).then(|| bundle.to_path_buf())
}

fn writable(path: &Path) -> bool {
    let Ok(raw) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(raw.as_ptr(), libc::W_OK) == 0 }
}

pub fn location_problem(bundle: &Path) -> Option<&'static str> {
    location_problem_for(bundle, &crate::paths::data_root())
}

fn location_problem_for(bundle: &Path, data: &Path) -> Option<&'static str> {
    use std::os::unix::fs::MetadataExt;
    if bundle
        .components()
        .any(|c| c.as_os_str() == "AppTranslocation")
    {
        return Some("translocated");
    }
    let parent = bundle.parent()?;
    if !(writable(parent) && writable(bundle)) {
        return Some("read-only");
    }
    let device = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    match (device(bundle), device(data)) {
        (Some(app), Some(data)) if app == data => None,
        _ => Some("other-volume"),
    }
}

fn stage_in(
    root: &Path,
    archive: &[u8],
    sha256: &str,
    expected: &str,
    current: &str,
    requirement: String,
) -> Result<Staged, UpdateError> {
    let staging = Staging::create(root).map_err(|e| UpdateError::new("install", e))?;
    let file = staging
        .write(ARCHIVE, archive)
        .map_err(|e| UpdateError::new("install", e))?;
    let written = std::fs::read(&file).map_err(|e| UpdateError::new("install", e))?;
    if stage::digest(written.as_slice()).map_err(|e| UpdateError::new("install", e))? != sha256 {
        return Err(UpdateError::new(
            "verify",
            "the staged archive changed after it was verified",
        ));
    }
    let unpacked = staging.dir().join(UNPACKED);
    std::fs::create_dir(&unpacked).map_err(|e| UpdateError::new("install", e))?;
    let app = unpack(&written, &unpacked)?;
    verify_identity(&app, expected, current)?;
    check_signature(&app, &requirement)?;
    #[cfg(not(debug_assertions))]
    verify_gatekeeper(&app)?;
    Ok(Staged {
        staging,
        app,
        requirement,
    })
}

fn unpack(archive: &[u8], dir: &Path) -> Result<PathBuf, UpdateError> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    tar.set_overwrite(false);
    tar.unpack(dir).map_err(|e| UpdateError::new("verify", e))?;

    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| UpdateError::new("install", e))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    let [app] = entries.as_slice() else {
        return Err(UpdateError::new(
            "verify",
            "the archive must hold exactly one app bundle",
        ));
    };
    let is_dir = std::fs::symlink_metadata(app).is_ok_and(|m| m.file_type().is_dir());
    if !is_dir || app.extension().is_none_or(|ext| ext != "app") {
        return Err(UpdateError::new(
            "verify",
            "the archive does not hold an app bundle",
        ));
    }
    Ok(app.clone())
}

fn verify_identity(app: &Path, expected: &str, current: &str) -> Result<(), UpdateError> {
    let info: plist::Dictionary = plist::from_file(app.join("Contents").join("Info.plist"))
        .map_err(|e| UpdateError::new("verify", e))?;
    let field = |key: &str| info.get(key).and_then(plist::Value::as_string);
    check_identity(
        field("CFBundleIdentifier"),
        field("CFBundleShortVersionString"),
        expected,
        current,
    )
}

fn check_identity(
    identifier: Option<&str>,
    version: Option<&str>,
    expected: &str,
    current: &str,
) -> Result<(), UpdateError> {
    if identifier != Some(BUNDLE_ID) {
        return Err(UpdateError::new(
            "verify",
            "the bundle identifier does not match",
        ));
    }
    check_version(version, expected, current)
}

fn requirement(team: &str) -> Result<String, UpdateError> {
    let well_formed = team.len() == 10
        && team
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if !well_formed {
        return Err(UpdateError::new(
            "verify",
            "the pinned team id is malformed",
        ));
    }
    Ok(format!(
        "=anchor apple generic and identifier \"{BUNDLE_ID}\" \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
         and certificate leaf[subject.OU] = \"{team}\""
    ))
}

fn check_signature(app: &Path, requirement: &str) -> Result<(), UpdateError> {
    let output = Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "-R"])
        .arg(requirement)
        .arg(app)
        .output()
        .map_err(|e| UpdateError::new("verify", e))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(UpdateError::new(
            "verify",
            String::from_utf8_lossy(&output.stderr).trim(),
        ))
    }
}

#[cfg(not(debug_assertions))]
fn verify_gatekeeper(app: &Path) -> Result<(), UpdateError> {
    let output = Command::new("/usr/sbin/spctl")
        .args(["--assess", "--type", "execute"])
        .arg(app)
        .output()
        .map_err(|e| UpdateError::new("verify", e))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(UpdateError::new(
            "verify",
            String::from_utf8_lossy(&output.stderr).trim(),
        ))
    }
}

fn swap(staged: &Path, bundle: &Path) -> std::io::Result<()> {
    let from = CString::new(staged.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    let to = CString::new(bundle.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

pub fn sweep(bundle: &Path) {
    let Some(parent) = bundle.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(suffix) = name
            .to_str()
            .and_then(|n| n.strip_prefix(LEGACY_STAGING_PREFIX))
        else {
            continue;
        };
        if uuid::Uuid::parse_str(suffix).is_err() {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
