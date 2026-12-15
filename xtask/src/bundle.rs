use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

const ICON_SOURCE: &str = "app/macos/AppIcon.icon";
const ICON_FALLBACK: &str = "app/macos/AppIcon.icns";
const NAME: &str = "Thelemail";
const EXECUTABLE: &str = "thelemail";
const HELPER: &str = "thelemail-preview";
const MINIMUM_MACOS: &str = "13.0";
const LOCALIZATIONS: [&str; 4] = ["en", "de", "fr", "pt-PT"];
const UNIVERSAL: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
const ARCHITECTURES: [&str; 2] = ["arm64", "x86_64"];
const TESTKIT_MARKER: &[u8] = b"ThelemailTestkit";

const ENTITLEMENTS: &str = "app/macos/thelemail.entitlements";
const HELPER_ENTITLEMENTS: &str = "app/macos/preview.entitlements";
const RELEASE_IDENTIFIER: &str = "com.thelemail.desktop";

pub struct Signing {
    identity: String,
    profile: PathBuf,
}

impl Signing {
    pub fn from_env() -> Result<Self, String> {
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{name} is not set"))
        };
        let identity = var("APPLE_SIGNING_IDENTITY")?;
        let profile = PathBuf::from(var("APPLE_PROVISIONING_PROFILE_PATH")?);
        if !profile.is_file() {
            return Err(format!("no provisioning profile at {}", profile.display()));
        }
        Ok(Self { identity, profile })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Debug,
    Release,
    Profiling,
}

impl Profile {
    pub(crate) fn dir(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Release => "release",
            Self::Profiling => "profiling",
        }
    }
}

pub struct Options {
    pub profile: Profile,
    pub universal: bool,
    pub signing: Option<Signing>,
}

pub fn run(root: &Path, options: Options) -> Result<PathBuf, String> {
    let Options {
        profile,
        universal,
        signing,
    } = options;
    let targets: Vec<Option<&str>> = if universal {
        UNIVERSAL.iter().copied().map(Some).collect()
    } else {
        vec![None]
    };
    for target in &targets {
        build(root, profile, *target)?;
    }
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let built = |target: Option<&str>, name: &str| match target {
        Some(triple) => target_dir.join(triple).join(profile.dir()).join(name),
        None => target_dir.join(profile.dir()).join(name),
    };
    let out = if universal {
        target_dir
            .join("universal-apple-darwin")
            .join(profile.dir())
    } else {
        target_dir.join(profile.dir())
    };
    let app = out.join(format!("{NAME}.app"));
    if app.exists() {
        std::fs::remove_dir_all(&app).map_err(|e| format!("removing {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    let resources = contents.join("Resources");
    for dir in [&macos, &resources] {
        std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    }
    for name in [EXECUTABLE, HELPER] {
        let inputs: Vec<PathBuf> = targets.iter().map(|t| built(*t, name)).collect();
        let binary = macos.join(name);
        if universal {
            lipo(&inputs, &binary)?;
        } else {
            copy(&inputs[0], &binary)?;
        }
        check_binary(&binary, universal)?;
    }
    let frameworks = contents.join("Frameworks");
    std::fs::create_dir_all(&frameworks)
        .map_err(|e| format!("creating {}: {e}", frameworks.display()))?;
    let runtime = frameworks.join("libonnxruntime.dylib");
    copy(
        &crate::onnxruntime::library(&target_dir, &crate::onnxruntime::MACOS_ARM64)?,
        &runtime,
    )?;
    let ocr = crate::tesseract::build(root, &target_dir)?;
    let mut libraries = Vec::new();
    for library in &ocr.libraries {
        let name = library
            .file_name()
            .ok_or_else(|| format!("{} has no file name", library.display()))?;
        let into = frameworks.join(name);
        copy(library, &into)?;
        libraries.push(into);
    }
    let tessdata = resources.join("tessdata");
    std::fs::create_dir_all(&tessdata)
        .map_err(|e| format!("creating {}: {e}", tessdata.display()))?;
    for file in &ocr.tessdata {
        let name = file
            .file_name()
            .ok_or_else(|| format!("{} has no file name", file.display()))?;
        copy(file, &tessdata.join(name))?;
    }
    compile_icon(root, &resources)?;
    copy(&root.join(ICON_FALLBACK), &resources.join("AppIcon.icns"))?;
    let identifier = if profile == Profile::Release || signing.is_some() {
        RELEASE_IDENTIFIER
    } else {
        "com.thelemail.desktop.dev"
    };
    std::fs::write(contents.join("Info.plist"), info_plist(identifier))
        .map_err(|e| format!("writing Info.plist: {e}"))?;
    if let Some(signing) = &signing {
        copy(
            &signing.profile,
            &contents.join("embedded.provisionprofile"),
        )?;
    }
    let identity = signing.as_ref().map(|s| s.identity.as_str());
    sign(&runtime, identity, None, true)?;
    for library in &libraries {
        sign(library, identity, None, true)?;
    }
    let helper = macos.join(HELPER);
    sign(
        &helper,
        identity,
        Some(&root.join(HELPER_ENTITLEMENTS)),
        signing.is_some(),
    )?;
    let entitlements = signing.as_ref().map(|_| root.join(ENTITLEMENTS));
    sign(&app, identity, entitlements.as_deref(), signing.is_some())?;
    check_entitlements(&helper, Some(&root.join(HELPER_ENTITLEMENTS)))?;
    check_entitlements(&app, entitlements.as_deref())?;
    Ok(app)
}

fn build(root: &Path, profile: Profile, target: Option<&str>) -> Result<(), String> {
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    build
        .current_dir(root)
        .env("MACOSX_DEPLOYMENT_TARGET", MINIMUM_MACOS)
        .args(["build", "--locked", "-p", EXECUTABLE, "-p", HELPER]);
    if let Some(target) = target {
        build.args(["--target", target]);
    }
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
        return Err(format!(
            "building {EXECUTABLE} for {} failed",
            target.unwrap_or("the host")
        ));
    }
    Ok(())
}

fn lipo(inputs: &[PathBuf], output: &Path) -> Result<(), String> {
    let status = Command::new("lipo")
        .arg("-create")
        .arg("-output")
        .arg(output)
        .args(inputs)
        .status()
        .map_err(|e| format!("running lipo: {e}"))?;
    if !status.success() {
        return Err(format!("lipo for {} failed", output.display()));
    }
    Ok(())
}

fn check_binary(binary: &Path, universal: bool) -> Result<(), String> {
    let bytes = std::fs::read(binary).map_err(|e| format!("reading {}: {e}", binary.display()))?;
    if carries_testkit(&bytes) {
        return Err(format!("{} carries the trust testkit", binary.display()));
    }
    if !universal {
        return Ok(());
    }
    let output = Command::new("lipo")
        .arg("-archs")
        .arg(binary)
        .output()
        .map_err(|e| format!("running lipo: {e}"))?;
    let archs = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !has_every_architecture(&archs) {
        return Err(format!(
            "{} is not universal ({})",
            binary.display(),
            archs.trim()
        ));
    }
    Ok(())
}

pub(crate) fn carries_testkit(bytes: &[u8]) -> bool {
    bytes
        .windows(TESTKIT_MARKER.len())
        .any(|window| window == TESTKIT_MARKER)
}

fn has_every_architecture(archs: &str) -> bool {
    let present: BTreeSet<&str> = archs.split_whitespace().collect();
    ARCHITECTURES.iter().all(|arch| present.contains(arch))
}

fn sign(
    path: &Path,
    identity: Option<&str>,
    entitlements: Option<&Path>,
    hardened: bool,
) -> Result<(), String> {
    let mut sign = Command::new("codesign");
    sign.arg("--force");
    if hardened {
        sign.args(["--options", "runtime"]);
    }
    if let Some(entitlements) = entitlements {
        sign.arg("--entitlements").arg(entitlements);
    }
    match identity {
        Some(identity) => {
            sign.args(["--timestamp", "--sign", identity]);
        }
        None => {
            sign.args(["--sign", "-"]);
        }
    }
    let status = sign
        .arg(path)
        .status()
        .map_err(|e| format!("running codesign: {e}"))?;
    if !status.success() {
        return Err(format!("signing {} failed", path.display()));
    }
    Ok(())
}

fn check_entitlements(path: &Path, expected: Option<&Path>) -> Result<(), String> {
    let output = Command::new("codesign")
        .args(["--display", "--entitlements", "-", "--xml"])
        .arg(path)
        .output()
        .map_err(|e| format!("running codesign: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "reading the entitlements of {} failed",
            path.display()
        ));
    }
    let signed = if output.stdout.iter().all(u8::is_ascii_whitespace) {
        plist::Dictionary::new()
    } else {
        plist::from_bytes(&output.stdout)
            .map_err(|e| format!("the entitlements of {} do not parse: {e}", path.display()))?
    };
    let wanted = match expected {
        Some(file) => {
            plist::from_file(file).map_err(|e| format!("{} does not parse: {e}", file.display()))?
        }
        None => plist::Dictionary::new(),
    };
    if signed != wanted {
        let keys = |d: &plist::Dictionary| d.keys().cloned().collect::<Vec<_>>().join(", ");
        return Err(format!(
            "{} is signed with [{}], expected [{}]",
            path.display(),
            keys(&signed),
            keys(&wanted)
        ));
    }
    Ok(())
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

    #[test]
    fn the_release_plist_is_what_the_updaters_check() {
        let info: plist::Dictionary =
            plist::from_bytes(info_plist(RELEASE_IDENTIFIER).as_bytes()).expect("plist");
        let field = |key: &str| info.get(key).and_then(plist::Value::as_string);
        assert_eq!(field("CFBundleIdentifier"), Some("com.thelemail.desktop"));
        assert_eq!(field("CFBundleExecutable"), Some(EXECUTABLE));
        assert_eq!(
            field("CFBundleShortVersionString"),
            Some(env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(field("LSMinimumSystemVersion"), Some("13.0"));
        let localizations: Vec<&str> = info
            .get("CFBundleLocalizations")
            .and_then(plist::Value::as_array)
            .expect("localizations")
            .iter()
            .filter_map(plist::Value::as_string)
            .collect();
        assert_eq!(localizations, ["en", "de", "fr", "pt-PT"]);
    }

    #[test]
    fn a_binary_is_universal_only_with_both_architectures() {
        assert!(has_every_architecture("x86_64 arm64\n"));
        assert!(!has_every_architecture("arm64\n"));
        assert!(!has_every_architecture("arm64e x86_64h"));
        assert!(!has_every_architecture(""));
    }

    #[test]
    fn the_testkit_marker_is_found_anywhere_in_a_binary() {
        assert!(carries_testkit(b"\0\0_ThelemailTestkitKeys\0"));
        assert!(!carries_testkit(b"\0\0_ThelemailTrust\0ThelemailTest\0"));
    }
}
