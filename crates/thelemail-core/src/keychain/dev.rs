use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::Read;

static LOCK: Mutex<()> = Mutex::new(());

fn store() -> PathBuf {
    crate::paths::data_root().join("dev-secrets.json")
}

fn key(service: &str, account: &str) -> String {
    format!("{service}/{account}")
}

fn load(path: &Path) -> Result<BTreeMap<String, String>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(err) => Err(err.to_string()),
    }
}

fn save(path: &Path, entries: &BTreeMap<String, String>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let staged = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec(entries).map_err(|e| e.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&staged)
        .map_err(|e| e.to_string())?;
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&staged, path).map_err(|e| e.to_string())
}

pub(super) fn hardening_available() -> bool {
    false
}

pub(super) fn read_in(path: &Path, service: &str, account: &str) -> Read {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    match load(path) {
        Ok(entries) => match entries.get(&key(service, account)) {
            Some(value) => Read::Found(value.clone()),
            None => Read::NotPresent,
        },
        Err(err) => Read::Failed(err),
    }
}

pub(super) fn write_in(
    path: &Path,
    service: &str,
    account: &str,
    value: &str,
) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut entries = load(path)?;
    entries.insert(key(service, account), value.to_owned());
    save(path, &entries)
}

pub(super) fn remove_in(path: &Path, service: &str, account: &str) -> Result<(), String> {
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut entries = load(path)?;
    if entries.remove(&key(service, account)).is_some() {
        save(path, &entries)?;
    }
    Ok(())
}

pub(super) fn read(service: &str, account: &str) -> Read {
    read_in(&store(), service, account)
}

pub(super) fn write(service: &str, account: &str, value: &str) -> Result<(), String> {
    write_in(&store(), service, account, value)
}

pub(super) fn remove(service: &str, account: &str) -> Result<(), String> {
    remove_in(&store(), service, account)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";

    #[test]
    fn secrets_round_trip_in_a_file_only_the_user_can_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dev-secrets.json");
        assert!(matches!(read_in(&path, "svc", ACCOUNT), Read::NotPresent));
        write_in(&path, "svc", ACCOUNT, "one").unwrap();
        write_in(&path, "other", ACCOUNT, "two").unwrap();
        assert!(matches!(read_in(&path, "svc", ACCOUNT), Read::Found(v) if v == "one"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        remove_in(&path, "svc", ACCOUNT).unwrap();
        assert!(matches!(read_in(&path, "svc", ACCOUNT), Read::NotPresent));
        assert!(matches!(read_in(&path, "other", ACCOUNT), Read::Found(v) if v == "two"));
    }
}
