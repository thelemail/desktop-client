use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

const MANIFEST: &str = "fixtures/search/ocr/manifest.json";
const SHIM: &str = "crates/thelemail-preview/ocr";
const MINIMUM_MACOS: &str = "13.0";

struct Source {
    name: &'static str,
    url: &'static str,
    sha256: &'static str,
    dir: &'static str,
}

const LEPTONICA: Source = Source {
    name: "leptonica-1.87.0.tar.gz",
    url: "https://github.com/DanBloomberg/leptonica/releases/download/1.87.0/leptonica-1.87.0.tar.gz",
    sha256: "c73363397f96eb1295602bf44d708a994ad42046c791bf03ea0505d829bdb6a7",
    dir: "leptonica-1.87.0",
};

const TESSERACT: Source = Source {
    name: "tesseract-5.5.5.tar.gz",
    url: "https://github.com/tesseract-ocr/tesseract/archive/refs/tags/5.5.5.tar.gz",
    sha256: "b02cf6f37cfc95be5bf7e4b2d39e51997b1ac41f7beb4e2bd16777bb67561c79",
    dir: "tesseract-5.5.5",
};

const LEPTONICA_FLAGS: &[&str] = &[
    "-DBUILD_SHARED_LIBS=ON",
    "-DBUILD_PROG=OFF",
    "-DSW_BUILD=OFF",
    "-DENABLE_ZLIB=OFF",
    "-DENABLE_PNG=OFF",
    "-DENABLE_GIF=OFF",
    "-DENABLE_JPEG=OFF",
    "-DENABLE_TIFF=OFF",
    "-DENABLE_WEBP=OFF",
    "-DENABLE_OPENJPEG=OFF",
];

const TESSERACT_FLAGS: &[&str] = &[
    "-DBUILD_SHARED_LIBS=ON",
    "-DBUILD_TRAINING_TOOLS=OFF",
    "-DBUILD_TESTS=OFF",
    "-DDISABLE_ARCHIVE=ON",
    "-DDISABLE_CURL=ON",
    "-DDISABLE_TIFF=ON",
    "-DGRAPHICS_DISABLED=ON",
    "-DDISABLED_LEGACY_ENGINE=ON",
    "-DOPENMP_BUILD=OFF",
    "-DENABLE_NATIVE=OFF",
    "-DENABLE_CCACHE=OFF",
    "-DINSTALL_CONFIGS=OFF",
    "-DSW_BUILD=OFF",
    "-DLEPT_TIFF_RESULT=1",
];

pub struct Built {
    pub libraries: Vec<PathBuf>,
    pub tessdata: Vec<PathBuf>,
}

pub fn build(root: &Path, target_dir: &Path) -> Result<Built, String> {
    let dir = target_dir.join("tesseract");
    create(&dir)?;
    let tessdata = tessdata(root, &dir)?;
    let stamp = stamp(root)?;
    let out = dir.join("out").join(&stamp);
    if !out.join("done").is_file() {
        if out.exists() {
            std::fs::remove_dir_all(&out)
                .map_err(|e| format!("removing {}: {e}", out.display()))?;
        }
        compile(root, &dir, &out)?;
        std::fs::write(out.join("done"), &stamp)
            .map_err(|e| format!("writing {}: {e}", out.display()))?;
    }
    let lib = out.join("lib");
    let mut libraries: Vec<PathBuf> = std::fs::read_dir(&lib)
        .map_err(|e| format!("reading {}: {e}", lib.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    libraries.sort();
    Ok(Built {
        libraries,
        tessdata,
    })
}

pub fn shim_name() -> &'static str {
    if cfg!(windows) {
        "thelemail_ocr.dll"
    } else {
        "libthelemail_ocr.dylib"
    }
}

pub fn install_dev(root: &Path, target_dir: &Path, profile: &str) -> Result<PathBuf, String> {
    let built = build(root, target_dir)?;
    let dest = target_dir.join(profile);
    let data = dest.join("tessdata");
    create(&data)?;
    for library in &built.libraries {
        copy(library, &dest.join(file_name(library)?))?;
    }
    for file in &built.tessdata {
        copy(file, &data.join(file_name(file)?))?;
    }
    Ok(dest)
}

fn file_name(path: &Path) -> Result<&std::ffi::OsStr, String> {
    path.file_name()
        .ok_or_else(|| format!("{} has no file name", path.display()))
}

fn create(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copying {}: {e}", from.display()))
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn verified(path: &Path, sha256: &str, size: Option<u64>) -> Result<bool, String> {
    if !path.is_file() {
        return Ok(false);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    Ok(size.is_none_or(|s| s == bytes.len() as u64) && digest(&bytes) == sha256)
}

fn fetch(url: &str, path: &Path, sha256: &str, size: Option<u64>) -> Result<(), String> {
    if verified(path, sha256, size)? {
        return Ok(());
    }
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
        .arg(path)
        .arg(url)
        .status()
        .map_err(|e| format!("running curl: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_file(path);
        return Err(format!("downloading {url} failed"));
    }
    if !verified(path, sha256, size)? {
        let _ = std::fs::remove_file(path);
        return Err(format!(
            "{} does not match its pinned digest",
            path.display()
        ));
    }
    Ok(())
}

pub struct Pin {
    pub lang: String,
    pub size: u64,
    pub sha256: String,
}

pub fn pins(root: &Path) -> Result<(String, Vec<Pin>), String> {
    let path = root.join(MANIFEST);
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let manifest: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("{} does not parse: {e}", path.display()))?;
    let commit = manifest["tessdata"]["commit"]
        .as_str()
        .ok_or("the manifest has no tessdata commit")?
        .to_owned();
    let pins = manifest["files"]
        .as_array()
        .ok_or("the manifest has no files")?
        .iter()
        .filter(|f| f["source"] == "tessdata")
        .map(|f| {
            let lang = f["path"]
                .as_str()
                .and_then(|p| p.strip_suffix(".traineddata"))
                .ok_or("a tessdata entry has no path")?;
            Ok(Pin {
                lang: lang.to_owned(),
                size: f["size"].as_u64().ok_or("a tessdata entry has no size")?,
                sha256: f["sha256"]
                    .as_str()
                    .ok_or("a tessdata entry has no digest")?
                    .to_owned(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((commit, pins))
}

fn tessdata(root: &Path, dir: &Path) -> Result<Vec<PathBuf>, String> {
    let (commit, pins) = pins(root)?;
    let data = dir.join("tessdata");
    create(&data)?;
    pins.iter()
        .map(|pin| {
            let path = data.join(format!("{}.traineddata", pin.lang));
            let url = format!(
                "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/{commit}/{}.traineddata",
                pin.lang
            );
            fetch(&url, &path, &pin.sha256, Some(pin.size))?;
            Ok(path)
        })
        .collect()
}

fn stamp(root: &Path) -> Result<String, String> {
    let mut hash = Sha256::new();
    for source in [&LEPTONICA, &TESSERACT] {
        hash.update(source.sha256.as_bytes());
    }
    for flag in LEPTONICA_FLAGS.iter().chain(TESSERACT_FLAGS) {
        hash.update(flag.as_bytes());
    }
    hash.update(MINIMUM_MACOS.as_bytes());
    for name in ["CMakeLists.txt", "ocr.cpp"] {
        let path = root.join(SHIM).join(name);
        hash.update(std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?);
    }
    Ok(hex::encode(hash.finalize())[..16].to_owned())
}

fn unpack(dir: &Path, source: &Source, into: &Path) -> Result<PathBuf, String> {
    let archive = dir.join(source.name);
    fetch(source.url, &archive, source.sha256, None)?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(into)
        .status()
        .map_err(|e| format!("running tar: {e}"))?;
    let src = into.join(source.dir);
    if !status.success() || !src.is_dir() {
        return Err(format!("unpacking {} failed", source.name));
    }
    Ok(src)
}

const MAC_ARCHS: [&str; 2] = ["arm64", "x86_64"];

fn platform_flags(prefix: &Path, arch: Option<&str>) -> Vec<String> {
    let mut flags = vec![
        "-DCMAKE_BUILD_TYPE=Release".to_owned(),
        format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()),
        "-DCMAKE_INSTALL_LIBDIR=lib".to_owned(),
        "-DCMAKE_FIND_PACKAGE_PREFER_CONFIG=ON".to_owned(),
        "-DCMAKE_DISABLE_FIND_PACKAGE_PkgConfig=ON".to_owned(),
        "-DCMAKE_IGNORE_PREFIX_PATH=/opt/homebrew;/usr/local;/opt/local".to_owned(),
    ];
    if cfg!(target_os = "macos") {
        flags.extend([
            format!("-DCMAKE_OSX_ARCHITECTURES={}", arch.unwrap_or("arm64")),
            "-DCMAKE_SYSTEM_NAME=Darwin".to_owned(),
            format!("-DCMAKE_SYSTEM_PROCESSOR={}", arch.unwrap_or("arm64")),
            format!("-DCMAKE_OSX_DEPLOYMENT_TARGET={MINIMUM_MACOS}"),
            "-DCMAKE_INSTALL_NAME_DIR=@rpath".to_owned(),
            "-DCMAKE_INSTALL_RPATH=@loader_path".to_owned(),
            "-DCMAKE_BUILD_WITH_INSTALL_RPATH=ON".to_owned(),
        ]);
    }
    if cfg!(windows) {
        flags.extend([
            "-A".to_owned(),
            "x64".to_owned(),
            "-DCMAKE_POLICY_DEFAULT_CMP0091=NEW".to_owned(),
            "-DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded".to_owned(),
        ]);
    }
    flags
}

fn cmake(src: &Path, build: &Path, flags: &[String]) -> Result<(), String> {
    let run = |args: &mut Command, what: &str| -> Result<(), String> {
        let status = args.status().map_err(|e| format!("running cmake: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("cmake {what} of {} failed", src.display()))
        }
    };
    run(
        Command::new("cmake")
            .arg("-S")
            .arg(src)
            .arg("-B")
            .arg(build)
            .args(flags),
        "configure",
    )?;
    let jobs = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .to_string();
    run(
        Command::new("cmake").arg("--build").arg(build).args([
            "--config",
            "Release",
            "--parallel",
            &jobs,
        ]),
        "build",
    )?;
    run(
        Command::new("cmake")
            .arg("--install")
            .arg(build)
            .args(["--config", "Release"]),
        "install",
    )
}

fn compile(root: &Path, dir: &Path, out: &Path) -> Result<(), String> {
    let work = out.join("work");
    create(&work)?;
    let leptonica_src = unpack(dir, &LEPTONICA, &work)?;
    let tesseract_src = unpack(dir, &TESSERACT, &work)?;
    let lib = out.join("lib");
    create(&lib)?;
    let archs: Vec<Option<&str>> = if cfg!(target_os = "macos") {
        MAC_ARCHS.iter().copied().map(Some).collect()
    } else {
        vec![None]
    };
    let mut slices = Vec::new();
    for arch in &archs {
        let name = arch.unwrap_or("native");
        let slice = out.join(name);
        compile_arch(
            root,
            &leptonica_src,
            &tesseract_src,
            &work.join(name),
            &slice,
            *arch,
        )?;
        let collected = slice.join("lib");
        create(&collected)?;
        for prefix in ["leptonica", "tesseract", "shim"] {
            collect(&slice.join(prefix), &collected)?;
        }
        slices.push(collected);
    }
    merge(&slices, &lib)?;
    if !lib.join(shim_name()).is_file() {
        return Err(format!("the OCR build produced no {}", shim_name()));
    }
    for arch in &archs {
        let slice = out.join(arch.unwrap_or("native"));
        std::fs::remove_dir_all(&slice)
            .map_err(|e| format!("removing {}: {e}", slice.display()))?;
    }
    std::fs::remove_dir_all(&work).map_err(|e| format!("removing {}: {e}", work.display()))
}

fn compile_arch(
    root: &Path,
    leptonica_src: &Path,
    tesseract_src: &Path,
    work: &Path,
    out: &Path,
    arch: Option<&str>,
) -> Result<(), String> {
    let leptonica = out.join("leptonica");
    let tesseract = out.join("tesseract");
    let shim = out.join("shim");

    let mut flags = platform_flags(&leptonica, arch);
    flags.extend(LEPTONICA_FLAGS.iter().map(|f| (*f).to_owned()));
    cmake(leptonica_src, &work.join("leptonica"), &flags)?;

    let mut flags = platform_flags(&tesseract, arch);
    flags.extend(TESSERACT_FLAGS.iter().map(|f| (*f).to_owned()));
    flags.push(format!("-DCMAKE_PREFIX_PATH={}", leptonica.display()));
    flags.push(format!(
        "-DLeptonica_DIR={}",
        leptonica
            .join("lib")
            .join("cmake")
            .join("leptonica")
            .display()
    ));
    cmake(tesseract_src, &work.join("tesseract"), &flags)?;

    let mut flags = platform_flags(&shim, arch);
    flags.push(format!(
        "-DCMAKE_PREFIX_PATH={};{}",
        tesseract.display(),
        leptonica.display()
    ));
    cmake(&root.join(SHIM), &work.join("shim"), &flags)
}

#[cfg(target_os = "macos")]
fn merge(slices: &[PathBuf], lib: &Path) -> Result<(), String> {
    let first = slices.first().ok_or("no OCR build slices")?;
    for entry in
        std::fs::read_dir(first).map_err(|e| format!("reading {}: {e}", first.display()))?
    {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let status = Command::new("lipo")
            .arg("-create")
            .args(slices.iter().map(|s| s.join(&name)))
            .arg("-output")
            .arg(lib.join(&name))
            .status()
            .map_err(|e| format!("running lipo: {e}"))?;
        if !status.success() {
            return Err(format!("merging {} failed", name.to_string_lossy()));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn merge(slices: &[PathBuf], lib: &Path) -> Result<(), String> {
    let first = slices.first().ok_or("no OCR build slices")?;
    for entry in
        std::fs::read_dir(first).map_err(|e| format!("reading {}: {e}", first.display()))?
    {
        let path = entry.map_err(|e| e.to_string())?.path();
        copy(&path, &lib.join(file_name(&path)?))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn collect(prefix: &Path, lib: &Path) -> Result<(), String> {
    let dir = prefix.join("lib");
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("reading {}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let is_dylib = path.extension().is_some_and(|e| e == "dylib");
        let link = std::fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true);
        if !is_dylib || link {
            continue;
        }
        let output = Command::new("otool")
            .arg("-D")
            .arg(&path)
            .output()
            .map_err(|e| format!("running otool: {e}"))?;
        let id = String::from_utf8_lossy(&output.stdout)
            .lines()
            .nth(1)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned();
        let name = id
            .strip_prefix("@rpath/")
            .ok_or_else(|| format!("{} has the install name {id:?}", path.display()))?;
        copy(&path, &lib.join(name))?;
    }
    Ok(())
}

#[cfg(windows)]
fn collect(prefix: &Path, lib: &Path) -> Result<(), String> {
    let dir = prefix.join("bin");
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("reading {}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("dll"))
        {
            copy(&path, &lib.join(file_name(&path)?))?;
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn collect(_: &Path, _: &Path) -> Result<(), String> {
    Err("the OCR libraries are built on macOS and Windows only".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_pins_five_languages() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let (commit, pins) = pins(root).unwrap();
        assert_eq!(commit, "65727574dfcd264acbb0c3e07860e4e9e9b22185");
        let langs: Vec<&str> = pins.iter().map(|p| p.lang.as_str()).collect();
        assert_eq!(langs, ["eng", "por", "rus", "fra", "deu"]);
        assert!(pins.iter().all(|p| p.size > 0 && p.sha256.len() == 64));
    }
}
