use std::collections::BTreeMap;
use std::fmt;

use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::decode_text;

pub const MANIFEST_LIMIT: usize = 64 * 1024;
pub const SIGNATURE_LIMIT: usize = 4 * 1024;
pub const CHANNEL: &str = "stable";
pub const PRODUCT: &str = "thelemail-desktop";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Platform {
    pub url: String,
    pub signature: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    pub pub_date: String,
    pub channel: String,
    pub platforms: BTreeMap<String, Platform>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    Unsigned,
    Signature,
    Comment,
    Channel,
    Malformed,
}

impl ManifestError {
    pub fn code(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Unsigned => "unsigned",
            Self::Signature => "signature",
            Self::Comment => "comment",
            Self::Channel => "channel",
            Self::Malformed => "malformed",
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLarge => "the manifest is larger than the limit",
            Self::Unsigned => "the manifest has no signature",
            Self::Signature => "the manifest signature does not verify against the pinned key",
            Self::Comment => "the signed comment does not match the manifest",
            Self::Channel => "the manifest is not for the stable channel",
            Self::Malformed => "the manifest does not parse",
        };
        f.write_str(text)
    }
}

impl std::error::Error for ManifestError {}

#[derive(Debug, Clone, PartialEq)]
pub struct Verified {
    pub manifest: Manifest,
    pub version: semver::Version,
    pub published: jiff::Timestamp,
}

pub fn trusted_comment(version: &str, pub_date: &str) -> String {
    format!("{PRODUCT} {version} {pub_date}")
}

pub fn parse(body: &[u8]) -> Result<Verified, ManifestError> {
    if body.len() > MANIFEST_LIMIT {
        return Err(ManifestError::TooLarge);
    }
    let manifest: Manifest = serde_json::from_slice(body).map_err(|_| ManifestError::Malformed)?;
    if manifest.channel != CHANNEL {
        return Err(ManifestError::Channel);
    }
    let version =
        semver::Version::parse(&manifest.version).map_err(|_| ManifestError::Malformed)?;
    let published: jiff::Timestamp = manifest
        .pub_date
        .parse()
        .map_err(|_| ManifestError::Malformed)?;
    if manifest.platforms.is_empty() || !manifest.platforms.values().all(well_formed) {
        return Err(ManifestError::Malformed);
    }
    Ok(Verified {
        manifest,
        version,
        published,
    })
}

fn well_formed(platform: &Platform) -> bool {
    let url = url::Url::parse(&platform.url).is_ok_and(|u| matches!(u.scheme(), "https" | "http"));
    let digest = platform.sha256.len() == 64
        && platform
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    url && digest && platform.size > 0 && !platform.signature.trim().is_empty()
}

pub fn verify_manifest(
    pubkey: &str,
    body: &[u8],
    minisig: &str,
) -> Result<Verified, ManifestError> {
    if body.len() > MANIFEST_LIMIT {
        return Err(ManifestError::TooLarge);
    }
    if minisig.len() > SIGNATURE_LIMIT {
        return Err(ManifestError::Signature);
    }
    if minisig.trim().is_empty() {
        return Err(ManifestError::Unsigned);
    }
    let key = decode_text("the public key", pubkey)
        .ok()
        .and_then(|text| PublicKey::decode(&text).ok())
        .ok_or(ManifestError::Signature)?;
    let signature = Signature::decode(minisig).map_err(|_| ManifestError::Signature)?;
    key.verify(body, &signature, false)
        .map_err(|_| ManifestError::Signature)?;
    let verified = parse(body)?;
    let expected = trusted_comment(&verified.manifest.version, &verified.manifest.pub_date);
    if signature.trusted_comment() != expected {
        return Err(ManifestError::Comment);
    }
    Ok(verified)
}

pub fn artefact_name(platform: &Platform) -> Option<String> {
    url::Url::parse(&platform.url)
        .ok()?
        .path_segments()?
        .next_back()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

pub fn matches_artefact(platform: &Platform, bytes: &[u8]) -> bool {
    bytes.len() as u64 == platform.size && hex::encode(Sha256::digest(bytes)) == platform.sha256
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    pub(crate) struct TestKey {
        pub pubkey: String,
        pub secret: String,
        pub password: String,
    }

    pub(crate) fn test_key() -> TestKey {
        let password = "correct horse".to_owned();
        let pair =
            minisign::KeyPair::generate_encrypted_keypair(Some(password.clone())).expect("keypair");
        let pubkey = STANDARD.encode(pair.pk.to_box().expect("pk box").into_string());
        let secret = STANDARD.encode(pair.sk.to_box(None).expect("sk box").into_string());
        TestKey {
            pubkey,
            secret,
            password,
        }
    }

    pub(crate) fn body(version: &str, pub_date: &str, channel: &str) -> Vec<u8> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "version": version,
            "notes": format!("Thelemail {version}"),
            "pub_date": pub_date,
            "channel": channel,
            "platforms": {
                "darwin-aarch64": {
                    "signature": "c2ln",
                    "url": format!("https://github.com/thelemail/desktop-client/releases/download/v{version}/Thelemail_{version}_universal.app.tar.gz"),
                    "sha256": "a".repeat(64),
                    "size": 1234
                }
            }
        }))
        .expect("json")
    }

    pub(crate) fn sign_with(key: &TestKey, body: &[u8], comment: &str) -> String {
        let text = String::from_utf8(STANDARD.decode(&key.secret).expect("b64")).expect("utf8");
        let sk = minisign::SecretKeyBox::from_string(&text)
            .expect("box")
            .into_secret_key(Some(key.password.clone()))
            .expect("decrypt");
        minisign::sign(None, &sk, body, Some(comment), None)
            .expect("sign")
            .into_string()
    }

    fn signed(key: &TestKey, version: &str, date: &str, channel: &str) -> (Vec<u8>, String) {
        let body = body(version, date, channel);
        let sig = sign_with(key, &body, &trusted_comment(version, date));
        (body, sig)
    }

    #[test]
    fn a_signed_manifest_verifies_and_parses() {
        let key = test_key();
        let (body, sig) = signed(&key, "0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        let verified = verify_manifest(&key.pubkey, &body, &sig).expect("verifies");
        assert_eq!(verified.version, semver::Version::new(0, 25, 0));
        assert_eq!(verified.manifest.platforms.len(), 1);
    }

    #[test]
    fn a_tampered_body_is_refused() {
        let key = test_key();
        let (mut body, sig) = signed(&key, "0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        let at = body.iter().position(|b| *b == b'5').expect("digit");
        body[at] = b'6';
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &sig),
            Err(ManifestError::Signature)
        );
    }

    #[test]
    fn a_signature_from_another_key_is_refused() {
        let key = test_key();
        let other = test_key();
        let (body, sig) = signed(&other, "0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &sig),
            Err(ManifestError::Signature)
        );
    }

    #[test]
    fn a_missing_or_garbled_signature_is_refused() {
        let key = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        assert_eq!(
            verify_manifest(&key.pubkey, &body, ""),
            Err(ManifestError::Unsigned)
        );
        assert_eq!(
            verify_manifest(
                &key.pubkey,
                &body,
                "untrusted comment: x\nnot a signature\n"
            ),
            Err(ManifestError::Signature)
        );
    }

    #[test]
    fn a_trusted_comment_that_disagrees_with_the_body_is_refused() {
        let key = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        let other_version = sign_with(
            &key,
            &body,
            &trusted_comment("0.26.0", "2026-12-01T10:00:00Z"),
        );
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &other_version),
            Err(ManifestError::Comment)
        );
        let other_date = sign_with(
            &key,
            &body,
            &trusted_comment("0.25.0", "2026-12-09T10:00:00Z"),
        );
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &other_date),
            Err(ManifestError::Comment)
        );
        let default = sign_with(&key, &body, "timestamp:1795000000");
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &default),
            Err(ManifestError::Comment)
        );
    }

    #[test]
    fn a_manifest_for_another_channel_is_refused() {
        let key = test_key();
        let (body, sig) = signed(&key, "0.25.0", "2026-12-01T10:00:00Z", "beta");
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &sig),
            Err(ManifestError::Channel)
        );
    }

    #[test]
    fn an_oversized_manifest_is_refused_before_any_parsing() {
        let key = test_key();
        let body = vec![b' '; MANIFEST_LIMIT + 1];
        let sig = sign_with(&key, &body, "x");
        assert_eq!(
            verify_manifest(&key.pubkey, &body, &sig),
            Err(ManifestError::TooLarge)
        );
    }

    #[test]
    fn malformed_platform_entries_are_refused() {
        let key = test_key();
        let date = "2026-12-01T10:00:00Z";
        let mutate = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut value: serde_json::Value =
                serde_json::from_slice(&body("0.25.0", date, CHANNEL)).expect("json");
            f(&mut value["platforms"]["darwin-aarch64"]);
            let body = serde_json::to_vec(&value).expect("json");
            let sig = sign_with(&key, &body, &trusted_comment("0.25.0", date));
            verify_manifest(&key.pubkey, &body, &sig)
        };
        assert_eq!(
            mutate(&|p| p["sha256"] = "A".repeat(64).into()),
            Err(ManifestError::Malformed)
        );
        assert_eq!(
            mutate(&|p| p["sha256"] = "ab".into()),
            Err(ManifestError::Malformed)
        );
        assert_eq!(
            mutate(&|p| p["size"] = 0.into()),
            Err(ManifestError::Malformed)
        );
        assert_eq!(
            mutate(&|p| p["url"] = "file:///etc/passwd".into()),
            Err(ManifestError::Malformed)
        );
        assert_eq!(
            mutate(&|p| {
                p.as_object_mut().expect("object").remove("sha256");
            }),
            Err(ManifestError::Malformed)
        );
    }

    #[test]
    fn the_artefact_check_needs_both_the_size_and_the_digest() {
        let bytes = b"payload";
        let platform = Platform {
            url: "https://github.com/a/b/releases/download/v1/Thelemail_1_x64-setup.exe".into(),
            signature: "c2ln".into(),
            sha256: hex::encode(Sha256::digest(bytes)),
            size: bytes.len() as u64,
        };
        assert!(matches_artefact(&platform, bytes));
        assert!(!matches_artefact(&platform, b"payloaD"));
        assert!(!matches_artefact(
            &Platform {
                size: 8,
                ..platform.clone()
            },
            bytes
        ));
        assert_eq!(
            artefact_name(&platform).as_deref(),
            Some("Thelemail_1_x64-setup.exe")
        );
    }
}
