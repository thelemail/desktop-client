use std::env;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const VIEW_BOX: &str = r#"viewBox="0 0 24 24""#;

fn main() {
    if let Err(err) = run() {
        eprintln!("thelemail-ui icons: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(|e| e.to_string())?);
    let out = PathBuf::from(env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let dir = manifest.join("assets/icons");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", dir.display());

    let names = names(&dir)?;
    fs::write(out.join("icons.rs"), generate(&names, &dir))
        .map_err(|e| format!("writing icons.rs: {e}"))
}

fn names(dir: &Path) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "svg") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| format!("{}: not a UTF-8 name", path.display()))?;
        let valid = name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
        if !valid {
            return Err(format!("'{name}' is not a kebab-case icon name"));
        }
        let source = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !source.contains(VIEW_BOX) {
            return Err(format!("'{name}' does not use the 24 unit grid"));
        }
        names.push(name.to_string());
    }
    names.sort();
    Ok(names)
}

fn variant(name: &str) -> String {
    name.split('-')
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|c| c.to_ascii_uppercase().to_string() + chars.as_str())
                .unwrap_or_default()
        })
        .collect()
}

fn generate(names: &[String], dir: &Path) -> String {
    let mut out = String::new();
    out.push_str("#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum IconName {\n");
    for name in names {
        let _ = writeln!(out, "    {},", variant(name));
    }
    out.push_str("}\n\nimpl IconName {\n");
    let _ = writeln!(out, "    pub const ALL: [Self; {}] = [", names.len());
    for name in names {
        let _ = writeln!(out, "        Self::{},", variant(name));
    }
    out.push_str("    ];\n\n");

    let arms = |out: &mut String, sig: &str, value: &dyn Fn(&str) -> String| {
        let _ = writeln!(out, "    {sig} {{\n        match self {{");
        for name in names {
            let _ = writeln!(
                out,
                "            Self::{} => {},",
                variant(name),
                value(name)
            );
        }
        out.push_str("        }\n    }\n\n");
    };
    arms(&mut out, "pub const fn name(self) -> &'static str", &|n| {
        format!("{n:?}")
    });
    arms(&mut out, "pub const fn path(self) -> &'static str", &|n| {
        format!("{:?}", format!("icons/{n}.svg"))
    });
    arms(&mut out, "pub const fn svg(self) -> &'static [u8]", &|n| {
        format!("include_bytes!({:?})", dir.join(format!("{n}.svg")))
    });

    out.push_str("    pub fn from_path(path: &str) -> Option<Self> {\n        match path {\n");
    for name in names {
        let _ = writeln!(
            out,
            "            {:?} => Some(Self::{}),",
            format!("icons/{name}.svg"),
            variant(name)
        );
    }
    out.push_str("            _ => None,\n        }\n    }\n}\n");
    out
}
