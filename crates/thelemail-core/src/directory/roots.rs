use std::sync::OnceLock;

pub const DIRECTORY_SIGNING_KEY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web-client/trust-roots/directory-signing-key.asc"
));

pub const OFFICIAL_SENDER_POLICY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../web-client/trust-roots/official-sender.json"
));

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

pub fn directory_root() -> Option<&'static Root> {
    static ROOT: OnceLock<Option<Root>> = OnceLock::new();
    ROOT.get_or_init(|| Root::from_armored(DIRECTORY_SIGNING_KEY))
        .as_ref()
}

pub(crate) fn js_trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}
