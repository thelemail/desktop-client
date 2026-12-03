use std::sync::Arc;

use thelemail_keystore::{Keystore, MailScope, PostQuantumRule, SignatureVerdict};
use thelemail_store::trust::StoredVerdict;

use super::format::key_id_hex;
use crate::Core;
use crate::directory::official::{is_official_address, official_keys};
use crate::directory::retired::{before_retirement, signed_while_current};
use crate::directory::verify::Statement;
use crate::directory::{self, Outcome};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderKeys {
    Official(Vec<String>),
    Directory {
        armored: String,
        pq_armored: Option<String>,
        statement: Box<Statement>,
    },
}

impl SenderKeys {
    pub fn directory(verification: &directory::verify::Verification) -> Self {
        Self::Directory {
            armored: verification.public_key_armored.clone(),
            pq_armored: verification.pq_public_key_armored.clone(),
            statement: Box::new(verification.statement.clone()),
        }
    }

    fn post_quantum_since_ms(&self) -> Option<i64> {
        match self {
            Self::Official(_) => None,
            Self::Directory { statement, .. } => statement
                .pq_key
                .as_ref()?
                .key_transitions
                .iter()
                .map(|t| t.retired_at_millis)
                .min(),
        }
    }

    fn post_quantum_rule(
        &self,
        stored_at_millis: Option<i64>,
    ) -> Result<Option<PostQuantumRule>, String> {
        let Some(since_ms) = self.post_quantum_since_ms() else {
            return Ok(None);
        };
        let received_at_ms = stored_at_millis.ok_or_else(|| "received_at_required".to_owned())?;
        Ok(Some(PostQuantumRule {
            since_ms,
            received_at_ms,
        }))
    }

    fn armored(&self) -> Vec<String> {
        match self {
            Self::Official(keys) => keys.clone(),
            Self::Directory {
                armored,
                pq_armored,
                ..
            } => std::iter::once(armored)
                .chain(pq_armored)
                .cloned()
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLookup {
    Keys(SenderKeys),
    NoKeys,
    Unreachable,
}

pub fn wants_keys(direction: &str, source: &str, sender: &str) -> bool {
    direction != "sent" && (is_official_address(sender) || source == "internal")
}

pub async fn sender_keys(
    core: &Arc<Core>,
    account_id: &str,
    direction: &str,
    source: &str,
    sender: &str,
) -> KeyLookup {
    if !wants_keys(direction, source, sender) {
        return KeyLookup::NoKeys;
    }
    if is_official_address(sender) {
        let keys = official_keys();
        return if keys.is_empty() {
            KeyLookup::NoKeys
        } else {
            KeyLookup::Keys(SenderKeys::Official(keys.to_vec()))
        };
    }
    from_directory(directory::sender(core, account_id, sender, None).await)
}

pub fn from_directory(outcome: Outcome<directory::Sender>) -> KeyLookup {
    match outcome {
        Outcome::Verified(found) => KeyLookup::Keys(SenderKeys::directory(&found.verification)),
        Outcome::Refused(_) | Outcome::NotFound => KeyLookup::NoKeys,
        Outcome::Unreachable(_) => KeyLookup::Unreachable,
    }
}

pub fn open(
    ks: &Keystore,
    account_id: &str,
    ciphertext: &[u8],
    keys: &[String],
    post_quantum: Option<PostQuantumRule>,
) -> Result<(Vec<u8>, Option<SignatureVerdict>), String> {
    let (mut current, mut verdict) = ks
        .decrypt_verified(
            account_id,
            ciphertext,
            keys,
            MailScope::Storage,
            post_quantum,
        )
        .map_err(str::to_owned)?;
    for _ in 0..thelemail_mime::MAX_PGP_LAYERS {
        let Ok(text) = std::str::from_utf8(&current) else {
            break;
        };
        if !thelemail_mime::is_pgp_encrypted_mime(text) {
            break;
        }
        let Some(armor) = thelemail_mime::extract_pgp_armor(text) else {
            return Err("missing PGP payload".to_owned());
        };
        let (inner, layer) = ks
            .decrypt_verified(
                account_id,
                armor.as_bytes(),
                keys,
                MailScope::External,
                post_quantum,
            )
            .map_err(str::to_owned)?;
        if let Some(layer) = layer.filter(|v| v.state != "none") {
            verdict = Some(layer);
        }
        current = inner;
    }
    Ok((current, verdict))
}

pub fn stored(verdict: &SignatureVerdict) -> StoredVerdict {
    StoredVerdict {
        state: verdict.state.to_owned(),
        key_fingerprint_hex: verdict
            .key_fingerprint_hex
            .as_ref()
            .map(|f| f.to_lowercase()),
        signed_at_millis: verdict.signed_at_millis,
        previous_key_retired_at_millis: None,
    }
}

pub fn previous_signer(verdict: &SignatureVerdict, statement: &Statement) -> Option<String> {
    if verdict.state != "unknown_key" {
        return None;
    }
    let issuer_fp = verdict
        .issuer_fingerprint_hex
        .as_deref()
        .map(str::to_lowercase);
    let issuer_id = verdict.issuer_key_id_hex.as_deref().map(str::to_lowercase);
    statement
        .key_transitions
        .iter()
        .find(|t| match (&issuer_fp, &issuer_id) {
            (Some(fp), _) => t.previous_key_fingerprint == *fp,
            (None, Some(id)) => key_id_hex(&t.previous_key_fingerprint) == *id,
            (None, None) => false,
        })
        .map(|t| t.previous_key_fingerprint.clone())
}

pub fn settle_previous(
    retry: &SignatureVerdict,
    previous_fingerprint: &str,
    retired_at_millis: i64,
    stored_at_millis: Option<i64>,
) -> Option<StoredVerdict> {
    let signer = retry.key_fingerprint_hex.as_deref().map(str::to_lowercase);
    if signer.as_deref() != Some(previous_fingerprint) {
        return None;
    }
    if retry.state != "valid" {
        return Some(stored(retry));
    }
    if !before_retirement(retry.signed_at_millis, retired_at_millis) {
        return Some(StoredVerdict {
            state: "invalid".to_owned(),
            ..stored(retry)
        });
    }
    if !signed_while_current(stored_at_millis, retry.signed_at_millis, retired_at_millis) {
        return None;
    }
    Some(StoredVerdict {
        previous_key_retired_at_millis: Some(retired_at_millis),
        ..stored(retry)
    })
}

pub struct Verified {
    pub mime: Vec<u8>,
    pub verdict: Option<StoredVerdict>,
}

pub async fn verify(
    core: &Arc<Core>,
    account_id: &str,
    sender: &str,
    keys: &SenderKeys,
    ciphertext: &[u8],
    stored_at_millis: Option<i64>,
) -> Result<Verified, String> {
    let ks = core.keystore();
    let rule = keys.post_quantum_rule(stored_at_millis)?;
    let (mime, verdict) = open(ks, account_id, ciphertext, &keys.armored(), rule)?;
    let mut result = verdict.as_ref().map(stored);
    if let (SenderKeys::Directory { statement, .. }, Some(verdict)) = (keys, &verdict)
        && let Some(fingerprint) = previous_signer(verdict, statement)
        && let Outcome::Verified(Some(previous)) =
            directory::previous_key(core, account_id, sender, statement, &fingerprint).await
        && let Ok((_, Some(retry))) = open(
            ks,
            account_id,
            ciphertext,
            &[keys.armored(), vec![previous.public_key_armored.clone()]].concat(),
            rule,
        )
        && let Some(settled) = settle_previous(
            &retry,
            &previous.fingerprint,
            previous.retired_at_millis,
            stored_at_millis,
        )
    {
        result = Some(settled);
    }
    Ok(Verified {
        mime,
        verdict: result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::retired::RETIRED_KEY_SKEW_MS;
    use crate::directory::verify::KeyTransition;

    const RETIRED: i64 = 1_790_000_000_000;

    fn statement(previous: &str) -> Statement {
        Statement {
            account_id: "acc".into(),
            address: "ada@thelemail.test".into(),
            issued_at: "2026-10-01T00:00:00Z".into(),
            key_algorithm: "openpgp-curve25519-v6".into(),
            key_fingerprint: "aa".repeat(32),
            key_transitions: vec![KeyTransition {
                previous_key_fingerprint: previous.into(),
                retired_at: "2026-09-22T12:53:20Z".into(),
                retired_at_millis: RETIRED,
                signature: "s".into(),
            }],
            pq_key: None,
            signing_key_fingerprint: "bb".repeat(20),
            version: 4,
        }
    }

    fn verdict(state: &'static str, fp: Option<&str>, signed_at: Option<i64>) -> SignatureVerdict {
        SignatureVerdict {
            state,
            key_fingerprint_hex: fp.map(str::to_owned),
            signed_at_millis: signed_at,
            issuer_fingerprint_hex: None,
            issuer_key_id_hex: None,
            reason: None,
            post_quantum: false,
        }
    }

    #[test]
    fn a_sender_switched_when_its_earliest_post_quantum_transition_retired() {
        let mut stmt = statement(&"cc".repeat(32));
        let classic = SenderKeys::Directory {
            armored: "external".into(),
            pq_armored: None,
            statement: Box::new(stmt.clone()),
        };
        assert_eq!(classic.post_quantum_since_ms(), None);
        let transition = |at: i64| KeyTransition {
            previous_key_fingerprint: "dd".repeat(32),
            retired_at: String::new(),
            retired_at_millis: at,
            signature: "s".into(),
        };
        stmt.pq_key = Some(crate::directory::verify::ScopedKey {
            key_algorithm: "openpgp-mldsa65-mlkem768-v6".into(),
            key_fingerprint: "ee".repeat(32),
            key_transitions: vec![transition(RETIRED), transition(RETIRED - 5_000)],
        });
        let switched = SenderKeys::Directory {
            armored: "external".into(),
            pq_armored: Some("pq".into()),
            statement: Box::new(stmt),
        };
        assert_eq!(switched.post_quantum_since_ms(), Some(RETIRED - 5_000));
        assert_eq!(SenderKeys::Official(vec![]).post_quantum_since_ms(), None);
        assert_eq!(
            switched.post_quantum_rule(Some(RETIRED + 60_000)),
            Ok(Some(PostQuantumRule {
                since_ms: RETIRED - 5_000,
                received_at_ms: RETIRED + 60_000,
            }))
        );
        assert_eq!(
            switched.post_quantum_rule(None),
            Err("received_at_required".to_owned())
        );
        assert_eq!(classic.post_quantum_rule(None), Ok(None));
    }

    #[test]
    fn an_unknown_issuer_is_matched_to_a_retired_key_by_fingerprint_or_key_id() {
        let v6 = format!("{}{}", "c1".repeat(8), "c2".repeat(24));
        let stmt = statement(&v6);
        let mut by_fp = verdict("unknown_key", None, None);
        by_fp.issuer_fingerprint_hex = Some(v6.to_uppercase());
        assert_eq!(previous_signer(&by_fp, &stmt), Some(v6.clone()));

        let mut by_id = verdict("unknown_key", None, None);
        by_id.issuer_key_id_hex = Some("C1".repeat(8));
        assert_eq!(previous_signer(&by_id, &stmt), Some(v6.clone()));

        let mut other = verdict("unknown_key", None, None);
        other.issuer_key_id_hex = Some("d1".repeat(8));
        assert_eq!(previous_signer(&other, &stmt), None);
        assert_eq!(
            previous_signer(&verdict("invalid", None, None), &stmt),
            None
        );
    }

    #[test]
    fn a_previous_key_signature_counts_only_while_that_key_was_current() {
        let prev = "cc".repeat(32);
        let before = Some(RETIRED - 60_000);
        let ok = settle_previous(
            &verdict("valid", Some(&prev), before),
            &prev,
            RETIRED,
            before,
        )
        .expect("settled");
        assert_eq!(ok.state, "valid");
        assert_eq!(ok.previous_key_retired_at_millis, Some(RETIRED));

        let late = Some(RETIRED + RETIRED_KEY_SKEW_MS);
        let forged = settle_previous(&verdict("valid", Some(&prev), late), &prev, RETIRED, before)
            .expect("settled");
        assert_eq!(forged.state, "invalid");
        assert_eq!(forged.previous_key_retired_at_millis, None);

        assert_eq!(
            settle_previous(&verdict("valid", Some(&prev), before), &prev, RETIRED, late),
            None
        );
        assert_eq!(
            settle_previous(
                &verdict("valid", Some(&"dd".repeat(32)), before),
                &prev,
                RETIRED,
                before
            ),
            None
        );
        let bad = settle_previous(
            &verdict("invalid", Some(&prev), None),
            &prev,
            RETIRED,
            before,
        )
        .expect("settled");
        assert_eq!(bad.state, "invalid");
    }
}
