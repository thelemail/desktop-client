use std::path::Path;
use std::process::ExitCode;

fn run() -> Result<String, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [archive] = args.as_slice() else {
        return Err("usage: sign-update <archive>".to_owned());
    };
    let env = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let secret = env("TAURI_SIGNING_PRIVATE_KEY")?;
    let password = env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD")?;
    let name = Path::new(archive)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{archive} names no file"))?;
    let bytes = std::fs::read(archive).map_err(|e| format!("{archive}: {e}"))?;
    let timestamp = jiff::Timestamp::now().as_second();
    let signature = thelemail_release::sign::sign_update(
        thelemail_release::PUBKEY,
        &secret,
        &password,
        name,
        &bytes,
        timestamp,
    )?;
    let out = format!("{archive}.sig");
    std::fs::write(&out, signature).map_err(|e| format!("{out}: {e}"))?;
    Ok(out)
}

fn main() -> ExitCode {
    match run() {
        Ok(out) => {
            println!("sign-update: wrote {out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("sign-update: {err}");
            ExitCode::FAILURE
        }
    }
}
