#[cfg(not(debug_assertions))]
const DB_KEY_SERVICE: &str = "com.thelemail.desktop.dbkey";
#[cfg(not(debug_assertions))]
const REFRESH_SERVICE: &str = "com.thelemail.desktop.refresh";
#[cfg(not(debug_assertions))]
const LOCAL_HALF_SERVICE: &str = "com.thelemail.desktop.localhalf";
#[cfg(debug_assertions)]
const DB_KEY_SERVICE: &str = "com.thelemail.desktop.dev.dbkey";
#[cfg(debug_assertions)]
const REFRESH_SERVICE: &str = "com.thelemail.desktop.dev.refresh";
#[cfg(debug_assertions)]
const LOCAL_HALF_SERVICE: &str = "com.thelemail.desktop.dev.localhalf";
#[cfg(not(debug_assertions))]
const SEARCH_SERVICE: &str = "com.thelemail.desktop.search";
#[cfg(debug_assertions)]
const SEARCH_SERVICE: &str = "com.thelemail.desktop.dev.search";
#[cfg(not(debug_assertions))]
const UPDATES_SERVICE: &str = "com.thelemail.desktop.updates";
#[cfg(debug_assertions)]
const UPDATES_SERVICE: &str = "com.thelemail.desktop.dev.updates";
const UPDATES_ACCOUNT: &str = "accepted-release";
#[cfg(not(debug_assertions))]
const POLICY_SERVICE: &str = "com.thelemail.desktop.policy";
#[cfg(debug_assertions)]
const POLICY_SERVICE: &str = "com.thelemail.desktop.dev.policy";
const POLICY_ACCOUNT: &str = "accepted-versions";
#[cfg(not(debug_assertions))]
pub(crate) const DPOP_SERVICE: &str = "com.thelemail.desktop.dpop";
#[cfg(debug_assertions)]
pub(crate) const DPOP_SERVICE: &str = "com.thelemail.desktop.dev.dpop";

#[cfg(all(target_os = "macos", debug_assertions))]
mod dev;
#[cfg(target_os = "macos")]
#[cfg_attr(debug_assertions, allow(dead_code))]
mod macos;
#[cfg(all(target_os = "macos", debug_assertions))]
use dev as platform;
#[cfg(all(target_os = "macos", not(debug_assertions)))]
use macos as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[derive(Debug)]
pub enum Read {
    Found(String),
    NotPresent,
    Failed(String),
}

pub fn hardening_available() -> bool {
    platform::hardening_available()
}

fn read(service: &str, account: &str) -> Read {
    if crate::ids::account_id(account).is_err() {
        return Read::Failed("not a valid account id".to_owned());
    }
    platform::read(service, account)
}

fn write(service: &str, account: &str, value: &str) -> Result<(), String> {
    crate::ids::account_id(account)?;
    platform::write(service, account, value)
}

fn remove(service: &str, account: &str) -> Result<(), String> {
    crate::ids::account_id(account)?;
    platform::remove(service, account)
}

pub fn db_key(account_id: &str) -> Read {
    read(DB_KEY_SERVICE, account_id)
}

pub fn put_db_key(account_id: &str, key_hex: &str) -> Result<(), String> {
    write(DB_KEY_SERVICE, account_id, key_hex)
}

pub fn forget_db_key(account_id: &str) -> Result<(), String> {
    remove(DB_KEY_SERVICE, account_id)
}

pub fn search_record(account_id: &str) -> Read {
    read(SEARCH_SERVICE, account_id)
}

pub fn put_search_record(account_id: &str, value: &str) -> Result<(), String> {
    write(SEARCH_SERVICE, account_id, value)
}

pub fn forget_search_record(account_id: &str) -> Result<(), String> {
    remove(SEARCH_SERVICE, account_id)
}

pub fn refresh_cookie(account_id: &str) -> Read {
    read(REFRESH_SERVICE, account_id)
}

pub fn put_refresh_cookie(account_id: &str, value: &str) -> Result<(), String> {
    write(REFRESH_SERVICE, account_id, value)
}

pub fn forget_refresh_cookie(account_id: &str) -> Result<(), String> {
    remove(REFRESH_SERVICE, account_id)
}

pub fn local_half(account_id: &str) -> Read {
    read(LOCAL_HALF_SERVICE, account_id)
}

pub fn put_local_half(account_id: &str, value: &str) -> Result<(), String> {
    write(LOCAL_HALF_SERVICE, account_id, value)
}

pub fn forget_local_half(account_id: &str) -> Result<(), String> {
    remove(LOCAL_HALF_SERVICE, account_id)
}

#[cfg_attr(any(test, all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) fn dpop_key(account_id: &str) -> Read {
    read(DPOP_SERVICE, account_id)
}

#[cfg_attr(any(test, all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) fn put_dpop_key(account_id: &str, value: &str) -> Result<(), String> {
    write(DPOP_SERVICE, account_id, value)
}

#[cfg_attr(any(test, all(windows, not(debug_assertions))), allow(dead_code))]
pub(crate) fn forget_dpop_key(account_id: &str) -> Result<(), String> {
    remove(DPOP_SERVICE, account_id)
}

pub fn accepted_release() -> Read {
    platform::read(UPDATES_SERVICE, UPDATES_ACCOUNT)
}

pub fn put_accepted_release(value: &str) -> Result<(), String> {
    platform::write(UPDATES_SERVICE, UPDATES_ACCOUNT, value)
}

pub fn policy_marks() -> Read {
    platform::read(POLICY_SERVICE, POLICY_ACCOUNT)
}

pub fn put_policy_marks(value: &str) -> Result<(), String> {
    platform::write(POLICY_SERVICE, POLICY_ACCOUNT, value)
}

pub fn ensure_db_key(account_id: &str) -> Result<String, String> {
    match db_key(account_id) {
        Read::Found(key) => Ok(key),
        Read::NotPresent => {
            let key = thelemail_store::generate_db_key();
            put_db_key(account_id, &key)?;
            Ok(key)
        }
        Read::Failed(err) => Err(format!(
            "keychain read failed ({err}); refusing to mint a replacement key because that would orphan the existing mailbox cache"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SERVICE: &str = "com.thelemail.desktop.test.migration";

    #[test]
    fn a_debug_build_never_reads_the_installed_app_keychain() {
        for service in [
            DB_KEY_SERVICE,
            REFRESH_SERVICE,
            LOCAL_HALF_SERVICE,
            SEARCH_SERVICE,
            DPOP_SERVICE,
        ] {
            assert_eq!(
                cfg!(debug_assertions),
                service.starts_with("com.thelemail.desktop.dev."),
                "{service}"
            );
        }
    }

    #[test]
    fn a_hostile_account_never_reaches_the_keychain() {
        for hostile in ["../../etc/passwd", "", "NOT-A-UUID"] {
            assert!(matches!(read(TEST_SERVICE, hostile), Read::Failed(_)));
            assert!(write(TEST_SERVICE, hostile, "x").is_err());
            assert!(remove(TEST_SERVICE, hostile).is_err());
        }
    }
}
