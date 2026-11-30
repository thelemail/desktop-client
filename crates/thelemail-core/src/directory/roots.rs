use std::sync::OnceLock;

pub const DIRECTORY_SIGNING_KEY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web-client/trust-roots/directory-signing-key.asc"
));

pub const OFFICIAL_SENDER_POLICY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web-client/trust-roots/official-sender.json"
));

pub const TLOG_POLICY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web-client/trust-roots/tlog-policy.json"
));

#[cfg(feature = "devroot")]
const DEV_TLOG_POLICY: Option<&str> = option_env!("PUBLIC_TLOG_POLICY");

#[cfg(feature = "devroot")]
const DEV_DIRECTORY_SIGNING_KEY: Option<&str> =
    option_env!("PUBLIC_DIRECTORY_SIGNING_PUBLIC_KEY_ARMORED");

#[cfg(feature = "devroot")]
const DEV_OFFICIAL_SENDER_POLICY: Option<&str> = option_env!("PUBLIC_OFFICIAL_SENDER_POLICY");

pub fn directory_signing_key() -> &'static str {
    #[cfg(feature = "devroot")]
    if let Some(key) = DEV_DIRECTORY_SIGNING_KEY.filter(|k| !k.trim().is_empty()) {
        return key;
    }
    DIRECTORY_SIGNING_KEY
}

pub fn tlog_policy() -> &'static str {
    #[cfg(feature = "devroot")]
    if let Some(policy) = DEV_TLOG_POLICY.filter(|p| !p.trim().is_empty()) {
        return policy;
    }
    TLOG_POLICY
}

pub fn official_sender_policy() -> &'static str {
    #[cfg(feature = "devroot")]
    if let Some(policy) = DEV_OFFICIAL_SENDER_POLICY.filter(|p| !p.trim().is_empty()) {
        return policy;
    }
    OFFICIAL_SENDER_POLICY
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    pub armored: String,
    pub fingerprint: String,
}

impl Root {
    pub fn from_armored(armored: &str) -> Option<Self> {
        let armored = armored.trim();
        let key = thelemail_trust::verify::inspect(armored).ok()?;
        if key.private {
            return None;
        }
        Some(Self {
            armored: armored.to_owned(),
            fingerprint: key.fingerprint.to_lowercase(),
        })
    }
}

#[cfg(test)]
pub(crate) static TEST_ROOT: OnceLock<Root> = OnceLock::new();

pub fn directory_root() -> Option<&'static Root> {
    #[cfg(test)]
    if let Some(root) = TEST_ROOT.get() {
        return Some(root);
    }
    static ROOT: OnceLock<Option<Root>> = OnceLock::new();
    ROOT.get_or_init(|| Root::from_armored(directory_signing_key()))
        .as_ref()
}

pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_root_is_the_one_trust_compiles_in() {
        let dir = std::process::Command::new(std::env::var("GO").unwrap_or_else(|_| "go".into()))
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../trust"))
            .args(["list", "-m", "-f", "{{.Dir}}", "github.com/thelemail/trust"])
            .output()
            .expect("go list");
        assert!(
            dir.status.success(),
            "{}",
            String::from_utf8_lossy(&dir.stderr)
        );
        let dir = String::from_utf8(dir.stdout).expect("utf-8");
        let compiled = std::fs::read_to_string(
            std::path::Path::new(dir.trim()).join("roots/directory-signing-key.asc"),
        )
        .expect("trust root");
        assert_eq!(compiled.trim(), DIRECTORY_SIGNING_KEY.trim());
        let root = Root::from_armored(DIRECTORY_SIGNING_KEY).expect("embedded root");
        assert_eq!(root.fingerprint.len(), 64);
    }
}
