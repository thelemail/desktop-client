pub mod proof;

#[cfg(target_os = "macos")]
#[cfg_attr(any(test, debug_assertions), allow(dead_code))]
mod enclave;
#[cfg(windows)]
#[cfg_attr(any(test, debug_assertions), allow(dead_code))]
mod ncrypt;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use p256::ecdsa::SigningKey;
use p256::ecdsa::signature::Signer as _;
use p256::elliptic_curve::Generate as _;

pub use proof::{Claims, Jwk, ProofError};

pub const HEADER: &str = "DPoP";
pub const NONCE_HEADER: &str = "DPoP-Nonce";
const SKEW_TOLERANCE_MS: i64 = 30_000;

pub(crate) enum Key {
    Software(SigningKey),
    #[cfg(target_os = "macos")]
    #[cfg_attr(any(test, debug_assertions), allow(dead_code))]
    Enclave(enclave::Key),
    #[cfg(windows)]
    #[cfg_attr(any(test, debug_assertions), allow(dead_code))]
    Platform(ncrypt::Key),
}

impl Key {
    fn point(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Software(key) => Ok(key.verifying_key().to_sec1_bytes().into_vec()),
            #[cfg(target_os = "macos")]
            Self::Enclave(key) => key.point(),
            #[cfg(windows)]
            Self::Platform(key) => key.point(),
        }
    }

    fn sign(&self, input: &[u8]) -> Result<[u8; proof::SIGNATURE_LEN], String> {
        let signature = match self {
            Self::Software(key) => {
                let signature: p256::ecdsa::Signature = key.sign(input);
                signature.to_bytes().to_vec()
            }
            #[cfg(target_os = "macos")]
            Self::Enclave(key) => key.sign(input)?,
            #[cfg(windows)]
            Self::Platform(key) => key.sign(input)?,
        };
        proof::raw_signature(&signature).map_err(|err| err.to_string())
    }
}

pub(crate) struct Signer {
    key: Key,
    header: String,
}

pub(crate) struct Request<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub access: Option<&'a str>,
    pub nonce: Option<String>,
    pub iat: i64,
}

impl Signer {
    pub(crate) fn new(key: Key) -> Result<Self, String> {
        let jwk = Jwk::from_point(&key.point()?).map_err(|err| err.to_string())?;
        Ok(Self {
            header: proof::header(&jwk),
            key,
        })
    }

    pub(crate) fn proof(&self, request: Request<'_>) -> Result<String, String> {
        let claims = Claims {
            jti: proof::jti(),
            htm: request.method.to_ascii_uppercase(),
            htu: proof::normalize_uri(request.url).map_err(|err| err.to_string())?,
            iat: request.iat,
            ath: request.access.map(proof::access_token_hash),
            nonce: request.nonce,
        };
        let input = proof::signing_input(&self.header, &claims);
        let signature = self.key.sign(input.as_bytes())?;
        Ok(proof::assemble(&input, &signature))
    }
}

pub(crate) struct Dpop {
    signers: Mutex<HashMap<String, Arc<Signer>>>,
    ephemeral: OnceLock<Option<Arc<Signer>>>,
    nonces: Mutex<HashMap<String, String>>,
    #[cfg(test)]
    scope: String,
}

impl Default for Dpop {
    fn default() -> Self {
        Self {
            signers: Mutex::default(),
            ephemeral: OnceLock::new(),
            nonces: Mutex::default(),
            #[cfg(test)]
            scope: uuid::Uuid::new_v4().to_string(),
        }
    }
}

impl Dpop {
    #[cfg(not(test))]
    fn slot(&self, account_id: &str) -> String {
        account_id.to_owned()
    }

    #[cfg(test)]
    fn slot(&self, account_id: &str) -> String {
        format!("{}/{account_id}", self.scope)
    }

    #[cfg(test)]
    pub(crate) fn holds(&self, account_id: &str) -> bool {
        store::holds(&self.slot(account_id))
    }

    pub(crate) fn forget(&self, account_id: &str) -> Result<(), String> {
        crate::ids::account_id(account_id)?;
        self.release(account_id);
        store::remove(&self.slot(account_id))
    }

    pub(crate) fn discard(&self, account_id: &str) {
        if let Err(err) = self.forget(account_id) {
            tracing::warn!("dpop: proof key not removed: {err}");
        }
    }

    fn signer(&self, account_id: Option<&str>) -> Option<Arc<Signer>> {
        let Some(account_id) = account_id else {
            return self
                .ephemeral
                .get_or_init(|| {
                    generate()
                        .and_then(|key| Signer::new(Key::Software(key)))
                        .map(Arc::new)
                        .inspect_err(|err| tracing::warn!("dpop: no ephemeral key: {err}"))
                        .ok()
                })
                .clone();
        };
        let mut signers = self.signers.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(signer) = signers.get(account_id) {
            return Some(signer.clone());
        }
        match store::load_or_create(&self.slot(account_id)).and_then(Signer::new) {
            Ok(signer) => {
                let signer = Arc::new(signer);
                signers.insert(account_id.to_owned(), signer.clone());
                Some(signer)
            }
            Err(err) => {
                tracing::warn!("dpop: no proof key for the account: {err}");
                None
            }
        }
    }

    pub(crate) fn release(&self, account_id: &str) {
        self.signers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(account_id);
    }

    pub(crate) fn proof(
        &self,
        account_id: Option<&str>,
        method: &str,
        url: &str,
        access: Option<&str>,
        clock_offset_ms: i64,
    ) -> Option<String> {
        let signer = self.signer(account_id)?;
        let nonce = proof::origin(url).and_then(|origin| {
            self.nonces
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get(&origin)
                .cloned()
        });
        let request = Request {
            method,
            url,
            access,
            nonce,
            iat: issued_at(clock_offset_ms),
        };
        signer
            .proof(request)
            .inspect_err(|err| tracing::warn!("dpop: proof not built: {err}"))
            .ok()
    }

    pub(crate) fn observe(&self, url: &str, headers: &HashMap<String, String>) {
        let Some(nonce) = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(NONCE_HEADER))
            .map(|(_, value)| value.trim())
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        let Some(origin) = proof::origin(url) else {
            return;
        };
        self.nonces
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(origin, nonce.to_owned());
    }
}

pub fn wants_nonce(status: u16, headers: &HashMap<String, String>, body: Option<&[u8]>) -> bool {
    if status != 400 && status != 401 {
        return false;
    }
    let challenged = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("www-authenticate"))
        .any(|(_, value)| value.contains("use_dpop_nonce"));
    challenged
        || body
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
            .is_some_and(|v| v["error"]["code"] == "use_dpop_nonce")
}

fn issued_at(clock_offset_ms: i64) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    if clock_offset_ms.abs() > SKEW_TOLERANCE_MS {
        now + clock_offset_ms / 1000
    } else {
        now
    }
}

fn generate() -> Result<SigningKey, String> {
    SigningKey::try_generate().map_err(|err| err.to_string())
}

#[cfg_attr(any(test, debug_assertions), allow(dead_code))]
fn label(account_id: &str) -> String {
    format!("{}.{account_id}", crate::keychain::DPOP_SERVICE)
}

#[cfg_attr(any(test, all(windows, not(debug_assertions))), allow(dead_code))]
mod software {
    use p256::ecdsa::SigningKey;
    use zeroize::Zeroizing;

    use crate::keychain::{self, Read};

    pub(super) fn load(account_id: &str) -> Result<Option<SigningKey>, String> {
        match keychain::dpop_key(account_id) {
            Read::Found(stored) => {
                let stored = Zeroizing::new(stored);
                let bytes = Zeroizing::new(
                    hex::decode(stored.as_str()).map_err(|_| "stored proof key is not hex")?,
                );
                SigningKey::from_slice(&bytes)
                    .map(Some)
                    .map_err(|_| "stored proof key is not a P-256 scalar".to_owned())
            }
            Read::NotPresent => Ok(None),
            Read::Failed(err) => Err(err),
        }
    }

    pub(super) fn create(account_id: &str) -> Result<SigningKey, String> {
        let key = super::generate()?;
        let encoded = Zeroizing::new(hex::encode(key.to_bytes()));
        keychain::put_dpop_key(account_id, &encoded)?;
        Ok(key)
    }
}

#[cfg(test)]
mod store {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use zeroize::Zeroizing;

    use super::Key;

    static MEMORY: Mutex<Option<HashMap<String, Zeroizing<Vec<u8>>>>> = Mutex::new(None);

    pub(super) fn load_or_create(account_id: &str) -> Result<Key, String> {
        let mut memory = MEMORY.lock().unwrap_or_else(|p| p.into_inner());
        let memory = memory.get_or_insert_with(HashMap::new);
        if let Some(bytes) = memory.get(account_id) {
            return p256::ecdsa::SigningKey::from_slice(bytes)
                .map(Key::Software)
                .map_err(|err| err.to_string());
        }
        let key = super::generate()?;
        memory.insert(
            account_id.to_owned(),
            Zeroizing::new(key.to_bytes().to_vec()),
        );
        Ok(Key::Software(key))
    }

    pub(super) fn remove(account_id: &str) -> Result<(), String> {
        MEMORY
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_or_insert_with(HashMap::new)
            .remove(account_id);
        Ok(())
    }

    pub(super) fn holds(account_id: &str) -> bool {
        MEMORY
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|m| m.contains_key(account_id))
    }
}

#[cfg(all(not(test), debug_assertions))]
mod store {
    use super::{Key, software};

    pub(super) fn load_or_create(account_id: &str) -> Result<Key, String> {
        let key = match software::load(account_id)? {
            Some(key) => key,
            None => software::create(account_id)?,
        };
        Ok(Key::Software(key))
    }

    pub(super) fn remove(account_id: &str) -> Result<(), String> {
        crate::keychain::forget_dpop_key(account_id)
    }
}

#[cfg(all(not(test), not(debug_assertions), target_os = "macos"))]
mod store {
    use super::{Key, enclave, label, software};

    pub(super) fn load_or_create(account_id: &str) -> Result<Key, String> {
        let label = label(account_id);
        if let Some(key) = enclave::load(&label)? {
            return Ok(Key::Enclave(key));
        }
        if let Some(key) = software::load(account_id)? {
            return Ok(Key::Software(key));
        }
        match enclave::create(&label) {
            Ok(key) => Ok(Key::Enclave(key)),
            Err(err) => {
                tracing::warn!("dpop: secure enclave unavailable, using the keychain: {err}");
                software::create(account_id).map(Key::Software)
            }
        }
    }

    pub(super) fn remove(account_id: &str) -> Result<(), String> {
        let enclave = enclave::remove(&label(account_id));
        let keychain = crate::keychain::forget_dpop_key(account_id);
        enclave.and(keychain)
    }
}

#[cfg(all(not(test), not(debug_assertions), windows))]
mod store {
    use super::{Key, label, ncrypt};

    pub(super) fn load_or_create(account_id: &str) -> Result<Key, String> {
        let label = label(account_id);
        match ncrypt::load(&label)? {
            Some(key) => Ok(Key::Platform(key)),
            None => ncrypt::create(&label).map(Key::Platform),
        }
    }

    pub(super) fn remove(account_id: &str) -> Result<(), String> {
        ncrypt::remove(&label(account_id))
    }
}
