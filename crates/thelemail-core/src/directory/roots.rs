use std::sync::{OnceLock, PoisonError, RwLock};

pub const DIRECTORY_SIGNING_KEY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/roots/directory-signing-key.asc"
));

pub const OFFICIAL_SENDER_POLICY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/roots/official-sender.json"
));

pub const TLOG_POLICY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/roots/tlog-policy.json"
));

#[cfg(feature = "devroot")]
const DEV_POLICY_ANCHOR: Option<&str> = option_env!("PUBLIC_POLICY_ANCHOR");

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

#[cfg(not(feature = "devroot"))]
pub fn policy_anchor() -> Option<serde_json::Value> {
    None
}

#[cfg(feature = "devroot")]
pub fn policy_anchor() -> Option<serde_json::Value> {
    use base64::Engine as _;

    let text = DEV_POLICY_ANCHOR.filter(|a| !a.trim().is_empty())?;
    let mut anchor: serde_json::Value = serde_json::from_str(text).ok()?;
    let mut log: serde_json::Value = serde_json::from_str(tlog_policy()).ok()?;
    log.as_object_mut()?.remove("mode");
    let root = base64::engine::general_purpose::STANDARD.encode(anchor["root"].to_string());
    anchor["root"] = root.into();
    anchor["directoryKey"] = directory_signing_key().into();
    anchor["log"] = log;
    Some(anchor)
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

    pub fn signer(&self, fingerprint: &str) -> Option<Self> {
        let fingerprint = fingerprint.to_lowercase();
        let followed = FOLLOWED.read().unwrap_or_else(PoisonError::into_inner);
        if followed.is_empty() {
            return (self.fingerprint == fingerprint).then(|| self.clone());
        }
        followed
            .iter()
            .find(|r| r.fingerprint == fingerprint)
            .cloned()
    }
}

static FOLLOWED: RwLock<Vec<Root>> = RwLock::new(Vec::new());

pub(crate) fn follow(armored: &[String]) {
    let keys = armored
        .iter()
        .filter_map(|a| Root::from_armored(a))
        .collect();
    *FOLLOWED.write().unwrap_or_else(PoisonError::into_inner) = keys;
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

    fn trust_file(path: &str) -> String {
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
        std::fs::read_to_string(std::path::Path::new(dir.trim()).join(path)).expect("trust file")
    }

    #[test]
    fn the_embedded_root_is_the_one_trust_compiles_in() {
        let compiled = trust_file("roots/directory-signing-key.asc");
        assert_eq!(compiled.trim(), DIRECTORY_SIGNING_KEY.trim());
        let root = Root::from_armored(DIRECTORY_SIGNING_KEY).expect("embedded root");
        assert_eq!(root.fingerprint.len(), 64);
    }

    #[test]
    fn the_log_policy_is_the_one_trust_ships() {
        let trust: serde_json::Value =
            serde_json::from_str(&trust_file("tlog/production-policy.json")).expect("trust policy");
        let mut ours: serde_json::Value = serde_json::from_str(TLOG_POLICY).expect("policy");
        let mode = ours.as_object_mut().and_then(|p| p.remove("mode"));
        assert_eq!(mode, Some("enforce".into()));
        assert_eq!(ours, trust);
    }
}
