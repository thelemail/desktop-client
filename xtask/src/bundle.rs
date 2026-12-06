use std::path::{Path, PathBuf};
use std::process::Command;

const ICON_SOURCE: &str = "app/macos/AppIcon.icon";
const ICON_FALLBACK: &str = "app/macos/AppIcon.icns";
const NAME: &str = "Thelemail";
const EXECUTABLE: &str = "thelemail";
const MINIMUM_MACOS: &str = "13.0";
const LOCALIZATIONS: [&str; 4] = ["en", "de", "fr", "pt-PT"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Debug,
    Release,
    Profiling,
}

impl Profile {
    fn dir(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
            Self::Profiling => "profiling",
        }
    }
}

pub fn run(root: &Path, profile: Profile) -> Result<PathBuf, String> {
    let release = profile == Profile::Release;
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build.current_dir(root).args(["build", "-p", EXECUTABLE]);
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
    if !status.success() {
        return Err(format!("building {EXECUTABLE} failed"));
    }
    let profile = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join(profile.dir());
    let app = profile.join(format!("{NAME}.app"));
    if app.exists() {
        std::fs::remove_dir_all(&app).map_err(|e| format!("removing {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&macos, &resources] {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    copy(&profile.join(EXECUTABLE), &macos.join(EXECUTABLE))?;
    compile_icon(root, &resources)?;
    copy(&root.join(ICON_FALLBACK), &resources.join("AppIcon.icns"))?;
    let identifier = if release {
        "com.thelemail.desktop"
    } else {
        "com.thelemail.desktop.dev"
    };
    std::fs::write(contents.join("Info.plist"), info_plist(identifier))
        .map_err(|e| format!("writing Info.plist: {e}"))?;
    let status = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&app)
        .status()
        .map_err(|e| format!("running codesign: {e}"))?;
    if !status.success() {
        return Err(format!("signing {NAME}.app failed"));
    }
    Ok(app)
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copying {}: {e}", from.display()))
}

fn compile_icon(root: &Path, resources: &Path) -> Result<(), String> {
    let scratch = resources.join("actool");
    std::fs::create_dir_all(&scratch)
        .map_err(|e| format!("creating {}: {e}", scratch.display()))?;
    let output = Command::new("xcrun")
        .arg("actool")
        .arg(root.join(ICON_SOURCE))
        .arg("--compile")
        .arg(&scratch)
        .args([
            "--platform",
            "macosx",
            "--target-device",
            "mac",
            "--minimum-deployment-target",
            MINIMUM_MACOS,
            "--app-icon",
            "AppIcon",
            "--output-partial-info-plist",
        ])
        .arg(scratch.join("partial.plist"))
        .output()
        .map_err(|e| format!("running actool: {e}"))?;
    let car = scratch.join("Assets.car");
    if !output.status.success() || !car.exists() {
        return Err(format!(
            "compiling {ICON_SOURCE} failed: {}",
            String::from_utf8_lossy(&output.stdout).trim()
        ));
    }
    copy(&car, &resources.join("Assets.car"))?;
    std::fs::remove_dir_all(&scratch).map_err(|e| format!("removing {}: {e}", scratch.display()))
}

fn info_plist(identifier: &str) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let localizations: String = LOCALIZATIONS
        .iter()
        .map(|l| format!("\t\t<string>{l}</string>\n"))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>{NAME}</string>
	<key>CFBundleExecutable</key>
	<string>{EXECUTABLE}</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>CFBundleIconName</key>
	<string>AppIcon</string>
	<key>CFBundleIdentifier</key>
	<string>{identifier}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleLocalizations</key>
	<array>
{localizations}	</array>
	<key>CFBundleName</key>
	<string>{NAME}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key>
	<string>{MINIMUM_MACOS}</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSPrincipalClass</key>
	<string>NSApplication</string>
</dict>
</plist>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_is_named_and_points_at_the_icon_catalog() {
        let plist = info_plist("com.thelemail.desktop.dev");
        assert!(plist.contains("<key>CFBundleName</key>\n\t<string>Thelemail</string>"));
        assert!(plist.contains("<key>CFBundleIconName</key>\n\t<string>AppIcon</string>"));
        assert!(plist.contains("<string>com.thelemail.desktop.dev</string>"));
        assert!(plist.contains("\t\t<string>pt-PT</string>\n\t</array>"));
    }
}
