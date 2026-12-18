use security_framework::access_control::{ProtectionMode, SecAccessControl};
use security_framework::item::{
    ItemClass, ItemSearchOptions, KeyClass, Limit, Location, Reference, SearchResult,
};
use security_framework::key::{Algorithm, GenerateKeyOptions, KeyType, SecKey, Token};

const ERR_ITEM_NOT_FOUND: i32 = -25300;
const ERR_MISSING_ENTITLEMENT: i32 = -34018;
const PRIVATE_KEY_USAGE: usize = 1 << 30;

pub(crate) struct Key(SecKey);

fn search(label: &str) -> ItemSearchOptions {
    let mut options = ItemSearchOptions::new();
    options
        .class(ItemClass::key())
        .key_class(KeyClass::private())
        .label(label)
        .ignore_legacy_keychains();
    options
}

pub(super) fn load(label: &str) -> Result<Option<Key>, String> {
    let found = search(label).load_refs(true).limit(Limit::Max(1)).search();
    match found {
        Ok(items) => Ok(items.into_iter().find_map(|item| match item {
            SearchResult::Ref(Reference::Key(key)) => Some(Key(key)),
            _ => None,
        })),
        Err(err) if err.code() == ERR_ITEM_NOT_FOUND || err.code() == ERR_MISSING_ENTITLEMENT => {
            Ok(None)
        }
        Err(err) => Err(format!("secure enclave lookup failed ({})", err.code())),
    }
}

pub(super) fn create(label: &str) -> Result<Key, String> {
    let control = SecAccessControl::create_with_protection(
        Some(ProtectionMode::AccessibleAfterFirstUnlockThisDeviceOnly),
        PRIVATE_KEY_USAGE,
    )
    .map_err(|err| format!("secure enclave access control failed ({})", err.code()))?;
    let mut options = GenerateKeyOptions::default();
    options
        .set_key_type(KeyType::ec_sec_prime_random())
        .set_size_in_bits(256)
        .set_token(Token::SecureEnclave)
        .set_location(Location::DataProtectionKeychain)
        .set_label(label)
        .set_access_control(control);
    SecKey::new(&options)
        .map(Key)
        .map_err(|err| format!("secure enclave key creation failed ({})", err.code()))
}

pub(super) fn remove(label: &str) -> Result<(), String> {
    match search(label).delete() {
        Ok(()) => Ok(()),
        Err(err) if err.code() == ERR_ITEM_NOT_FOUND || err.code() == ERR_MISSING_ENTITLEMENT => {
            Ok(())
        }
        Err(err) => Err(format!(
            "secure enclave key removal failed ({})",
            err.code()
        )),
    }
}

impl Key {
    pub(super) fn point(&self) -> Result<Vec<u8>, String> {
        self.0
            .public_key()
            .and_then(|public| public.external_representation())
            .map(|data| data.to_vec())
            .ok_or_else(|| "secure enclave public key unavailable".to_owned())
    }

    pub(super) fn sign(&self, input: &[u8]) -> Result<Vec<u8>, String> {
        self.0
            .create_signature(Algorithm::ECDSASignatureMessageX962SHA256, input)
            .map_err(|err| format!("secure enclave signing failed ({})", err.code()))
    }
}
