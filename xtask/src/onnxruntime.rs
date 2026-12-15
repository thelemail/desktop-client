use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const VERSION: &str = "1.32.0";

pub struct Build {
    archive: &'static str,
    sha256: &'static str,
    library: &'static str,
}

pub const MACOS_ARM64: Build = Build {
    archive: "onnxruntime-osx-arm64-1.32.0.tgz",
    sha256: "8ddca23f532b9d4fbb279ba9b08dab6c0ac94fdc9aec2eb44a1db7049216c043",
    library: "onnxruntime-osx-arm64-1.32.0/lib/libonnxruntime.1.32.0.dylib",
};

pub const WINDOWS_X64: Build = Build {
    archive: "onnxruntime-win-x64-1.32.0.zip",
    sha256: "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
    library: "onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll",
};

fn verified(path: &Path, sha256: &str) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    Ok(hex::encode(Sha256::digest(&bytes)) == sha256)
}

pub fn library(target_dir: &Path, build: &Build) -> Result<PathBuf, String> {
    let dir = target_dir.join("onnxruntime");
    std::fs::create_dir_all(&dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let archive = dir.join(build.archive);
    if !verified(&archive, build.sha256)? {
        let url = format!(
            "https://github.com/microsoft/onnxruntime/releases/download/v{VERSION}/{}",
            build.archive
        );
        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--output",
            ])
            .arg(&archive)
            .arg(&url)
            .status()
            .map_err(|e| format!("running curl: {e}"))?;
        if !status.success() {
            let _ = std::fs::remove_file(&archive);
            return Err(format!("downloading {} failed", build.archive));
        }
        if !verified(&archive, build.sha256)? {
            let _ = std::fs::remove_file(&archive);
            return Err(format!(
                "{} does not match its pinned digest",
                build.archive
            ));
        }
    }
    let library = dir.join(build.library);
    let status = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir)
        .arg(build.library)
        .status()
        .map_err(|e| format!("running tar: {e}"))?;
    if !status.success() || !library.is_file() {
        return Err(format!("unpacking {} failed", build.archive));
    }
    Ok(library)
}
