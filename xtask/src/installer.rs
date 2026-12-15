use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::bundle::{Profile, carries_testkit};

const PRODUCT: &str = "Thelemail";
const EXECUTABLE: &str = "thelemail";
const HELPER: &str = "thelemail-preview";
const INSTALLED_EXECUTABLE: &str = "thelemail-desktop.exe";
const HELPER_FILE: &str = "thelemail-preview.exe";
const TRUST_LIBRARY: &str = "thelemail_trust.dll";
const RUNTIME_LIBRARY: &str = "onnxruntime.dll";
const SCRIPT: &str = "app/windows/installer.nsi";
const ICON: &str = "app/windows/icon.ico";
const PLUGIN: &str = "nsis_tauri_utils.dll";
const PLUGIN_URL: &str = "https://github.com/tauri-apps/nsis-tauri-utils/releases/download/nsis_tauri_utils-v0.5.3/nsis_tauri_utils.dll";
const PLUGIN_SHA256: &str = "5ba143b5db4a87d32d6e7802e033330aae56cbceabe0d1e3ba41948385ad4709";
const MAKENSIS_DEFAULT: &str = r"C:\Program Files (x86)\NSIS\makensis.exe";

pub fn run(root: &Path, profile: Profile) -> Result<PathBuf, String> {
    let version = env!("CARGO_PKG_VERSION");
    build(root, profile)?;
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let built = target_dir.join(profile.dir());
    let out = built.join("installer");
    let stage = out.join("stage");
    if stage.exists() {
        std::fs::remove_dir_all(&stage)
            .map_err(|e| format!("removing {}: {e}", stage.display()))?;
    }
    std::fs::create_dir_all(&stage).map_err(|e| format!("creating {}: {e}", stage.display()))?;
    let files = [
        (format!("{EXECUTABLE}.exe"), INSTALLED_EXECUTABLE),
        (HELPER_FILE.to_string(), HELPER_FILE),
        (TRUST_LIBRARY.to_string(), TRUST_LIBRARY),
    ];
    let runtime = crate::onnxruntime::library(&target_dir, &crate::onnxruntime::WINDOWS_X64)?;
    let runtime_size = std::fs::copy(&runtime, stage.join(RUNTIME_LIBRARY))
        .map_err(|e| format!("copying {}: {e}", runtime.display()))?;
    let mut size = runtime_size;
    let ocr = crate::tesseract::build(root, &target_dir)?;
    for (dir, files) in [("ocr", &ocr.libraries), ("tessdata", &ocr.tessdata)] {
        let into = stage.join(dir);
        std::fs::create_dir_all(&into).map_err(|e| format!("creating {}: {e}", into.display()))?;
        for file in files {
            let name = file
                .file_name()
                .ok_or_else(|| format!("{} has no file name", file.display()))?;
            size += std::fs::copy(file, into.join(name))
                .map_err(|e| format!("copying {}: {e}", file.display()))?;
        }
    }
    for (from, to) in &files {
        let source = built.join(from);
        let bytes =
            std::fs::read(&source).map_err(|e| format!("reading {}: {e}", source.display()))?;
        if carries_testkit(&bytes) {
            return Err(format!("{} carries the trust testkit", source.display()));
        }
        size += bytes.len() as u64;
        let target = stage.join(to);
        std::fs::write(&target, &bytes)
            .map_err(|e| format!("writing {}: {e}", target.display()))?;
    }
    for name in [INSTALLED_EXECUTABLE, HELPER_FILE] {
        check_identity(&stage.join(name), version)?;
    }
    let plugins = out.join("plugins");
    plugin(&plugins)?;
    let setup = out.join(format!("{PRODUCT}_{version}_x64-setup.exe"));
    if setup.exists() {
        std::fs::remove_file(&setup).map_err(|e| format!("removing {}: {e}", setup.display()))?;
    }
    makensis(
        root,
        &[
            ("APPVERSION", version.to_string()),
            ("STAGE", stage.display().to_string()),
            ("OUTFILE", setup.display().to_string()),
            ("PLUGINS", plugins.display().to_string()),
            ("ICON", root.join(ICON).display().to_string()),
            ("ESTIMATEDSIZE", estimated_size(size).to_string()),
        ],
    )?;
    check_identity(&setup, version)?;
    Ok(setup)
}

fn build(root: &Path, profile: Profile) -> Result<(), String> {
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build
        .current_dir(root)
        .args(["build", "--locked", "-p", EXECUTABLE, "-p", HELPER]);
    match profile {
        Profile::Debug => {}
        Profile::Release => {
            build.arg("--release");
        }
        Profile::Profiling => {
            build.args(["--profile", "profiling"]);
        }
    }
    let status = build.status().map_err(|e| format!("running cargo: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("building {EXECUTABLE} failed"))
    }
}

fn plugin(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let path = dir.join(PLUGIN);
    if !path.is_file() {
        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--output",
            ])
            .arg(&path)
            .arg(PLUGIN_URL)
            .status()
            .map_err(|e| format!("running curl: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&path);
            return Err(format!("downloading {PLUGIN} failed"));
        }
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    if hex::encode(Sha256::digest(&bytes)) == PLUGIN_SHA256 {
        Ok(())
    } else {
        let _ = std::fs::remove_file(&path);
        Err(format!("{PLUGIN} does not match its pinned digest"))
    }
}

fn makensis(root: &Path, defines: &[(&str, String)]) -> Result<(), String> {
    let program = std::env::var("MAKENSIS").unwrap_or_else(|_| {
        if Path::new(MAKENSIS_DEFAULT).is_file() {
            MAKENSIS_DEFAULT.to_string()
        } else {
            "makensis".to_string()
        }
    });
    let mut command = Command::new(program);
    command.current_dir(root.join(SCRIPT).parent().unwrap_or(root));
    command.args(["-V2", "-WX"]);
    for (name, value) in defines {
        command.arg(format!("-D{name}={value}"));
    }
    command.arg(Path::new(SCRIPT).file_name().unwrap_or_default());
    let status = command
        .status()
        .map_err(|e| format!("running makensis: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("makensis failed".into())
    }
}

fn estimated_size(bytes: u64) -> u64 {
    bytes.div_ceil(1024)
}

fn check_identity(path: &Path, version: &str) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    match identity(&bytes) {
        Some((product, found)) if product == PRODUCT && found == version => Ok(()),
        found => Err(format!(
            "{} has the version strings {found:?}, expected {PRODUCT} {version}",
            path.display()
        )),
    }
}

fn identity(bytes: &[u8]) -> Option<(String, String)> {
    use dataview::PodMethods;

    let mut words = vec![0u64; bytes.len().div_ceil(8)];
    for (word, chunk) in words.iter_mut().zip(bytes.chunks(8)) {
        let mut raw = [0u8; 8];
        raw[..chunk.len()].copy_from_slice(chunk);
        *word = u64::from_ne_bytes(raw);
    }
    let image = &words.as_slice().as_bytes()[..bytes.len()];
    let file = pelite::PeFile::from_bytes(image).ok()?;
    let info = file.resources().ok()?.version_info().ok()?;
    let lang = *info.translation().first()?;
    Some((
        info.value(lang, "ProductName")?,
        info.value(lang, "ProductVersion")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &[u8] = include_bytes!("../../fixtures/installer/thelemail-0.13.0.exe");
    const OTHER: &[u8] = include_bytes!("../../fixtures/installer/other-0.13.0.exe");

    #[test]
    fn the_version_strings_of_a_pe_are_read() {
        assert_eq!(
            identity(OURS),
            Some(("Thelemail".to_string(), "0.13.0".to_string()))
        );
        assert_ne!(
            identity(OTHER).map(|(p, _)| p).as_deref(),
            Some("Thelemail")
        );
    }

    #[test]
    fn anything_but_a_pe_with_version_strings_has_no_identity() {
        assert_eq!(identity(b"MZ not really"), None);
        assert_eq!(identity(&OURS[..512]), None);
        assert_eq!(identity(&[]), None);
    }

    #[test]
    fn the_estimated_size_rounds_up_to_whole_kibibytes() {
        assert_eq!(estimated_size(0), 0);
        assert_eq!(estimated_size(1), 1);
        assert_eq!(estimated_size(1024), 1);
        assert_eq!(estimated_size(1025), 2);
    }
}
