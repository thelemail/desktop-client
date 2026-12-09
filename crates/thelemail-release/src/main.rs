use std::path::Path;
use std::process::ExitCode;

use thelemail_release::{PUBKEY, manifest};

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

fn text(path: &str) -> Result<String, String> {
    String::from_utf8(read(path)?).map_err(|_| format!("{path} is not text"))
}

fn artefact(archive: &str, signature: &str) -> Result<String, String> {
    thelemail_release::verify(PUBKEY, &read(archive)?, &text(signature)?)?;
    Ok("signature matches the pinned key".to_owned())
}

fn release_manifest(body: &str, signature: &str, dir: &str) -> Result<String, String> {
    let verified = manifest::verify_manifest(PUBKEY, &read(body)?, &text(signature)?)
        .map_err(|e| e.to_string())?;
    for (target, platform) in &verified.manifest.platforms {
        if !platform.url.starts_with("https://github.com/") {
            return Err(format!(
                "{target}: {} is not a GitHub release url",
                platform.url
            ));
        }
        let name = manifest::artefact_name(platform)
            .ok_or_else(|| format!("{target}: the url names no file"))?;
        let path = Path::new(dir).join(&name);
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !manifest::matches_artefact(platform, &bytes) {
            return Err(format!(
                "{target}: {name} does not match its size and digest"
            ));
        }
        thelemail_release::verify(PUBKEY, &bytes, &platform.signature)
            .map_err(|e| format!("{target}: {e}"))?;
    }
    Ok(format!(
        "manifest {} is signed by the pinned key and matches {} platforms",
        verified.manifest.version,
        verified.manifest.platforms.len()
    ))
}

fn run() -> Result<String, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode, body, signature, dir] if mode == "manifest" => {
            release_manifest(body, signature, dir)
        }
        [archive, signature] => artefact(archive, signature),
        _ => Err("usage: verify-update <archive> <archive.sig>\n       verify-update manifest <latest.json> <latest.json.minisig> <dir>".to_owned()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(message) => {
            println!("verify-update: {message}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("verify-update: {err}");
            ExitCode::FAILURE
        }
    }
}
