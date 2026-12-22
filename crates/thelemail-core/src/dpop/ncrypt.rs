use std::ptr;

use windows_sys::Win32::Foundation::{NTE_BAD_KEYSET, NTE_NO_KEY};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ECCKEY_BLOB, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM,
    BCRYPT_ECDSA_PUBLIC_P256_MAGIC, MS_KEY_STORAGE_PROVIDER, MS_PLATFORM_CRYPTO_PROVIDER,
    NCRYPT_EXPORT_POLICY_PROPERTY, NCRYPT_KEY_HANDLE, NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG,
    NCryptCreatePersistedKey, NCryptDeleteKey, NCryptExportKey, NCryptFinalizeKey,
    NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSetProperty, NCryptSignHash,
};
use windows_sys::core::{HRESULT, PCWSTR};

const COORD: usize = 32;

pub(crate) struct Key(NCRYPT_KEY_HANDLE);

unsafe impl Send for Key {}
unsafe impl Sync for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { NCryptFreeObject(self.0) };
    }
}

struct Provider(NCRYPT_PROV_HANDLE);

impl Drop for Provider {
    fn drop(&mut self) {
        unsafe { NCryptFreeObject(self.0) };
    }
}

#[derive(Clone, Copy)]
enum Store {
    Platform,
    Software,
}

impl Store {
    fn name(self) -> PCWSTR {
        match self {
            Self::Platform => MS_PLATFORM_CRYPTO_PROVIDER,
            Self::Software => MS_KEY_STORAGE_PROVIDER,
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn failed(op: &str, status: HRESULT) -> String {
    format!("{op} failed with status {status:#010x}")
}

fn open_provider(store: Store) -> Result<Provider, String> {
    let mut handle: NCRYPT_PROV_HANDLE = 0;
    let status = unsafe { NCryptOpenStorageProvider(&mut handle, store.name(), 0) };
    if status != 0 {
        return Err(failed("NCryptOpenStorageProvider", status));
    }
    Ok(Provider(handle))
}

fn open(store: Store, name: &[u16]) -> Result<Option<Key>, String> {
    let provider = open_provider(store)?;
    let mut handle: NCRYPT_KEY_HANDLE = 0;
    let status = unsafe {
        NCryptOpenKey(
            provider.0,
            &mut handle,
            name.as_ptr(),
            0,
            NCRYPT_SILENT_FLAG,
        )
    };
    match status {
        0 => Ok(Some(Key(handle))),
        NTE_BAD_KEYSET | NTE_NO_KEY => Ok(None),
        other => Err(failed("NCryptOpenKey", other)),
    }
}

fn generate(store: Store, name: &[u16]) -> Result<Key, String> {
    let provider = open_provider(store)?;
    let mut handle: NCRYPT_KEY_HANDLE = 0;
    let status = unsafe {
        NCryptCreatePersistedKey(
            provider.0,
            &mut handle,
            BCRYPT_ECDSA_P256_ALGORITHM,
            name.as_ptr(),
            0,
            0,
        )
    };
    if status != 0 {
        return Err(failed("NCryptCreatePersistedKey", status));
    }
    let key = Key(handle);
    if let Store::Software = store {
        let policy: u32 = 0;
        let status = unsafe {
            NCryptSetProperty(
                key.0,
                NCRYPT_EXPORT_POLICY_PROPERTY,
                (&policy as *const u32).cast(),
                size_of::<u32>() as u32,
                NCRYPT_SILENT_FLAG,
            )
        };
        if status != 0 {
            return Err(failed("NCryptSetProperty", status));
        }
    }
    let status = unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) };
    if status != 0 {
        return Err(failed("NCryptFinalizeKey", status));
    }
    Ok(key)
}

pub(super) fn load(label: &str) -> Result<Option<Key>, String> {
    let name = wide(label);
    if let Some(key) = open(Store::Platform, &name).unwrap_or(None) {
        return Ok(Some(key));
    }
    open(Store::Software, &name)
}

pub(super) fn create(label: &str) -> Result<Key, String> {
    let name = wide(label);
    match generate(Store::Platform, &name) {
        Ok(key) => Ok(key),
        Err(err) => {
            tracing::warn!("dpop: platform key store unavailable, using the software store: {err}");
            generate(Store::Software, &name)
        }
    }
}

pub(super) fn remove(label: &str) -> Result<(), String> {
    let name = wide(label);
    let mut outcome = Ok(());
    for store in [Store::Platform, Store::Software] {
        let key = match open(store, &name) {
            Ok(Some(key)) => key,
            Ok(None) => continue,
            Err(err) => {
                if let Store::Software = store {
                    outcome = Err(err);
                }
                continue;
            }
        };
        let status = unsafe { NCryptDeleteKey(key.0, NCRYPT_SILENT_FLAG) };
        if status == 0 {
            std::mem::forget(key);
        } else {
            outcome = Err(failed("NCryptDeleteKey", status));
        }
    }
    outcome
}

impl Key {
    pub(super) fn point(&self) -> Result<Vec<u8>, String> {
        let header = size_of::<BCRYPT_ECCKEY_BLOB>();
        let mut blob = vec![0u8; header + 2 * COORD];
        let mut written = 0u32;
        let status = unsafe {
            NCryptExportKey(
                self.0,
                0,
                BCRYPT_ECCPUBLIC_BLOB,
                ptr::null(),
                blob.as_mut_ptr(),
                blob.len() as u32,
                &mut written,
                NCRYPT_SILENT_FLAG,
            )
        };
        if status != 0 {
            return Err(failed("NCryptExportKey", status));
        }
        let magic = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]);
        let length = u32::from_le_bytes([blob[4], blob[5], blob[6], blob[7]]);
        if written as usize != blob.len()
            || magic != BCRYPT_ECDSA_PUBLIC_P256_MAGIC
            || length as usize != COORD
        {
            return Err("unexpected public key blob".to_owned());
        }
        let mut point = Vec::with_capacity(1 + 2 * COORD);
        point.push(4);
        point.extend_from_slice(&blob[header..]);
        Ok(point)
    }

    pub(super) fn sign(&self, input: &[u8]) -> Result<Vec<u8>, String> {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(input);
        let mut signature = vec![0u8; 2 * COORD];
        let mut written = 0u32;
        let status = unsafe {
            NCryptSignHash(
                self.0,
                ptr::null(),
                digest.as_ptr(),
                digest.len() as u32,
                signature.as_mut_ptr(),
                signature.len() as u32,
                &mut written,
                NCRYPT_SILENT_FLAG,
            )
        };
        if status != 0 {
            return Err(failed("NCryptSignHash", status));
        }
        signature.truncate(written as usize);
        Ok(signature)
    }
}
