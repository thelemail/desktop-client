use std::process::ExitCode;

fn run() -> Result<String, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [config, body] = args.as_slice() else {
        return Err("usage: sign-manifest <tauri.conf.json> <latest.json>".to_owned());
    };
    let env = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let secret = env("TAURI_SIGNING_PRIVATE_KEY")?;
    let password = env("TAURI_SIGNING_PRIVATE_KEY_PASSWORD")?;
    let config = std::fs::read_to_string(config).map_err(|e| format!("{config}: {e}"))?;
    let pubkey = thelemail_release::pubkey_from_config(&config)?;
    let bytes = std::fs::read(body).map_err(|e| format!("{body}: {e}"))?;
    let signature = thelemail_release::sign::sign_manifest(&pubkey, &secret, &password, &bytes)?;
    let out = format!("{body}.minisig");
    std::fs::write(&out, signature).map_err(|e| format!("{out}: {e}"))?;
    Ok(out)
}

fn main() -> ExitCode {
    match run() {
        Ok(out) => {
            println!("sign-manifest: wrote {out}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("sign-manifest: {err}");
            ExitCode::FAILURE
        }
    }
}
