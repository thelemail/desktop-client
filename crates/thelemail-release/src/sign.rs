use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::decode_text;
use crate::manifest::{self, trusted_comment};

fn open(
    pubkey: &str,
    secret_key: &str,
    password: &str,
) -> Result<(minisign::PublicKey, minisign::SecretKey), String> {
    let secret = minisign::SecretKeyBox::from_string(&decode_text("the secret key", secret_key)?)
        .and_then(|b| b.into_secret_key(Some(password.to_owned())))
        .map_err(|e| format!("the secret key does not open: {e}"))?;
    let public = minisign::PublicKey::from_secret_key(&secret)
        .map_err(|e| format!("the public key does not derive: {e}"))?;
    let pinned = decode_text("the public key", pubkey)?;
    if pinned.lines().nth(1).map(str::trim) != Some(public.to_base64().as_str()) {
        return Err("the secret key does not belong to the pinned public key".to_owned());
    }
    Ok((public, secret))
}

pub fn sign_update(
    pubkey: &str,
    secret_key: &str,
    password: &str,
    name: &str,
    archive: &[u8],
    timestamp: i64,
) -> Result<String, String> {
    if name.is_empty() || name.contains(['/', '\t', '\n']) {
        return Err(format!("{name:?} is not a file name"));
    }
    let (public, secret) = open(pubkey, secret_key, password)?;
    let comment = format!("timestamp:{timestamp}\tfile:{name}");
    let signature = minisign::sign(
        Some(&public),
        &secret,
        archive,
        Some(&comment),
        Some("signature from the thelemail desktop release key"),
    )
    .map_err(|e| format!("signing failed: {e}"))?
    .into_string();
    let encoded = STANDARD.encode(signature);
    crate::verify(pubkey, archive, &encoded)?;
    Ok(encoded)
}

pub fn sign_manifest(
    pubkey: &str,
    secret_key: &str,
    password: &str,
    body: &[u8],
) -> Result<String, String> {
    let parsed = manifest::parse(body).map_err(|e| e.to_string())?;
    let (public, secret) = open(pubkey, secret_key, password)?;
    let comment = trusted_comment(&parsed.manifest.version, &parsed.manifest.pub_date);
    let signature = minisign::sign(
        Some(&public),
        &secret,
        body,
        Some(&comment),
        Some("signature from the thelemail desktop release key"),
    )
    .map_err(|e| format!("signing failed: {e}"))?
    .into_string();
    manifest::verify_manifest(pubkey, body, &signature).map_err(|e| e.to_string())?;
    Ok(signature)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::tests::{body, test_key};
    use crate::manifest::{CHANNEL, verify_manifest};

    #[test]
    fn a_signed_manifest_round_trips_through_the_verifier() {
        let key = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        let sig = sign_manifest(&key.pubkey, &key.secret, &key.password, &body).expect("signs");
        assert!(sig.contains("trusted comment: thelemail-desktop 0.25.0 2026-12-01T10:00:00Z"));
        assert!(verify_manifest(&key.pubkey, &body, &sig).is_ok());
    }

    #[test]
    fn a_key_that_is_not_the_pinned_one_does_not_sign() {
        let key = test_key();
        let other = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        assert!(sign_manifest(&other.pubkey, &key.secret, &key.password, &body).is_err());
    }

    #[test]
    fn a_wrong_password_does_not_sign() {
        let key = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", CHANNEL);
        assert!(sign_manifest(&key.pubkey, &key.secret, "wrong", &body).is_err());
    }

    #[test]
    fn a_signed_update_verifies_like_a_tauri_signature() {
        let key = test_key();
        let archive = b"Thelemail.app";
        let sig = sign_update(
            &key.pubkey,
            &key.secret,
            &key.password,
            "Thelemail_0.25.0_universal.app.tar.gz",
            archive,
            1_790_000_000,
        )
        .expect("signs");
        assert!(crate::verify(&key.pubkey, archive, &sig).is_ok());
        assert!(crate::verify(&key.pubkey, b"Thelemail.apP", &sig).is_err());
        let text = crate::decode_text("the signature", &sig).expect("base64 text");
        assert!(text.contains(
            "trusted comment: timestamp:1790000000\tfile:Thelemail_0.25.0_universal.app.tar.gz"
        ));
    }

    #[test]
    fn an_update_is_signed_only_by_the_pinned_key_and_its_password() {
        let key = test_key();
        let other = test_key();
        let sign = |pubkey: &str, password: &str| {
            sign_update(pubkey, &key.secret, password, "a.tar.gz", b"x", 0)
        };
        assert!(sign(&other.pubkey, &key.password).is_err());
        assert!(sign(&key.pubkey, "wrong").is_err());
        assert!(sign(&key.pubkey, &key.password).is_ok());
    }

    #[test]
    fn an_update_name_cannot_break_the_signed_comment() {
        let key = test_key();
        for name in ["", "dir/a.tar.gz", "a\tfile:b", "a\nb"] {
            assert!(
                sign_update(&key.pubkey, &key.secret, &key.password, name, b"x", 0).is_err(),
                "accepted {name:?}"
            );
        }
    }

    #[test]
    fn a_manifest_that_would_be_refused_is_not_signed() {
        let key = test_key();
        let body = body("0.25.0", "2026-12-01T10:00:00Z", "beta");
        assert!(sign_manifest(&key.pubkey, &key.secret, &key.password, &body).is_err());
    }
}
