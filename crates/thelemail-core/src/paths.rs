use std::path::PathBuf;

pub const RELEASE_IDENTIFIER: &str = "com.thelemail.desktop";
#[cfg(not(debug_assertions))]
pub const IDENTIFIER: &str = RELEASE_IDENTIFIER;
#[cfg(debug_assertions)]
pub const IDENTIFIER: &str = "com.thelemail.desktop.dev";

pub fn data_root() -> PathBuf {
    platform_root().join(IDENTIFIER)
}

pub fn accounts_root() -> PathBuf {
    data_root().join("accounts")
}

#[cfg(windows)]
pub fn logs_root() -> PathBuf {
    data_root().join("logs")
}

#[cfg(not(windows))]
pub fn logs_root() -> PathBuf {
    home().join("Library").join("Logs").join(IDENTIFIER)
}

#[cfg(windows)]
fn platform_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(not(windows))]
fn platform_root() -> PathBuf {
    home().join("Library").join("Application Support")
}

#[cfg(not(windows))]
fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn the_data_directory_matches_the_tauri_install() {
        let root = data_root();
        assert!(root.ends_with(format!("Library/Application Support/{IDENTIFIER}")));
        assert_eq!(accounts_root(), root.join("accounts"));
        assert_eq!(RELEASE_IDENTIFIER, "com.thelemail.desktop");
    }

    #[cfg(windows)]
    #[test]
    fn the_data_directory_matches_the_tauri_install() {
        let root = data_root();
        assert!(root.ends_with(IDENTIFIER));
        assert_eq!(accounts_root(), root.join("accounts"));
        assert_eq!(RELEASE_IDENTIFIER, "com.thelemail.desktop");
    }

    #[test]
    fn a_debug_build_never_shares_the_installed_app_data() {
        assert_eq!(cfg!(debug_assertions), IDENTIFIER != RELEASE_IDENTIFIER);
    }

    #[cfg(not(windows))]
    #[test]
    fn logs_go_to_the_user_logs_folder() {
        assert!(logs_root().ends_with(format!("Library/Logs/{IDENTIFIER}")));
    }

    #[cfg(windows)]
    #[test]
    fn logs_go_next_to_the_data() {
        assert_eq!(logs_root(), data_root().join("logs"));
    }
}
