use thelemail_i18n::m;
use thelemail_ui::icons::IconName;

use crate::router::SettingsSection;
use crate::settings::data::{label, nav_section};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub section: SettingsSection,
    pub target: Option<&'static str>,
    pub fallback: Option<&'static str>,
    pub icon: IconName,
    pub title: &'static str,
    pub words: &'static str,
}

impl Setting {
    fn new(
        section: SettingsSection,
        target: &'static str,
        icon: IconName,
        title: &'static str,
        words: &'static str,
    ) -> Self {
        Self {
            section,
            target: Some(target),
            fallback: None,
            icon,
            title,
            words,
        }
    }

    fn page(
        section: SettingsSection,
        icon: IconName,
        title: &'static str,
        words: &'static str,
    ) -> Self {
        Self {
            section,
            target: None,
            fallback: None,
            icon,
            title,
            words,
        }
    }

    fn or(mut self, fallback: &'static str) -> Self {
        self.fallback = Some(fallback);
        self
    }

    pub fn place(&self) -> &'static str {
        label(&nav_section(&self.section))
    }
}

pub const SIGNATURE: &str = "profile-signature-card";
pub const TWO_STEP: &str = "signin-card";
pub const THEME: &str = "appearance-mode-row";
pub const MARK_READ: &str = "reading-mark-read-row";
pub const REPLY_BUTTON: &str = "reading-reply-row";
pub const CONFIRM_EXTERNAL: &str = "sending-external";
pub const WARN_SUBJECT: &str = "sending-subject";
pub const WARN_UNENCRYPTED: &str = "sending-unencrypted";
pub const STRIP_TRACKING: &str = "privacy-strip";
pub const SPAM_HEADERS: &str = "privacy-spam";
pub const TIME_FORMAT: &str = "region-time-row";
pub const MEANING: &str = "search-meaning-row";
pub const SCANS: &str = "search-scans-row";
pub const HISTORY: &str = "search-history-row";

const QUICK: [&str; 4] = [SIGNATURE, TWO_STEP, THEME, MARK_READ];

pub fn settings() -> Vec<Setting> {
    use SettingsSection as S;
    vec![
        Setting::new(
            S::Reading,
            MARK_READ,
            IconName::Read,
            m::settings_reading_mark_read(),
            m::settings_words_mark_read(),
        ),
        Setting::new(
            S::Reading,
            REPLY_BUTTON,
            IconName::Reply,
            m::settings_sending_reply_button(),
            m::settings_words_reply_button(),
        ),
        Setting::new(
            S::Sending,
            "profile-sending",
            IconName::At,
            m::settings_profile_sending_identity(),
            m::settings_words_identity(),
        ),
        Setting::new(
            S::Sending,
            "profile-reply",
            IconName::Reply,
            m::settings_profile_reply_address(),
            m::settings_words_reply_to(),
        ),
        Setting::new(
            S::Sending,
            SIGNATURE,
            IconName::Edit,
            m::settings_profile_signature(),
            m::settings_words_signature(),
        ),
        Setting::new(
            S::Sending,
            CONFIRM_EXTERNAL,
            IconName::Sent,
            m::settings_sending_confirm_external(),
            m::settings_words_external(),
        ),
        Setting::new(
            S::Sending,
            WARN_SUBJECT,
            IconName::Warning,
            m::settings_sending_warn_subject(),
            m::settings_words_subject(),
        ),
        Setting::new(
            S::Sending,
            WARN_UNENCRYPTED,
            IconName::Unlock,
            m::settings_sending_warn_unencrypted(),
            m::settings_words_unencrypted(),
        ),
        Setting::new(
            S::Collections,
            "settings-folders-card",
            IconName::Folder,
            m::mail_collection_folders(),
            m::settings_words_folders(),
        ),
        Setting::new(
            S::Collections,
            "settings-labels-card",
            IconName::Label,
            m::mail_collection_labels(),
            m::settings_words_labels(),
        ),
        Setting::new(
            S::Search,
            MEANING,
            IconName::Search,
            m::settings_search_meaning(),
            m::settings_words_meaning(),
        ),
        Setting::new(
            S::Search,
            SCANS,
            IconName::Image,
            m::desktop_search_ocr(),
            m::settings_words_ocr(),
        ),
        Setting::new(
            S::Search,
            HISTORY,
            IconName::History,
            m::settings_search_history(),
            m::settings_words_history(),
        ),
        Setting::page(
            S::Offline,
            IconName::Drive,
            m::desktop_offline_title(),
            m::desktop_offline_body(),
        ),
        Setting::new(
            S::Import,
            "settings-import-card",
            IconName::FileUpload,
            m::settings_import_title(),
            m::settings_words_import(),
        ),
        Setting::new(
            S::Import,
            "import-export-row",
            IconName::Download,
            m::settings_account_export_row(),
            m::settings_words_export(),
        ),
        Setting::new(
            S::Profile,
            "profile-name",
            IconName::Profile,
            m::settings_profile_display_name(),
            m::settings_words_name(),
        ),
        Setting::new(
            S::Profile,
            "profile-card",
            IconName::Camera,
            m::settings_profile_change_photo(),
            m::settings_words_photo(),
        ),
        Setting::new(
            S::Profile,
            "profile-addresses",
            IconName::At,
            m::settings_profile_addresses(),
            m::settings_words_addresses(),
        ),
        Setting::new(
            S::Addresses,
            "address-group-0",
            IconName::Forward,
            m::settings_find_forwarding(),
            m::settings_words_forwarding(),
        ),
        Setting::new(
            S::Addresses,
            "address-group-0",
            IconName::Team,
            m::settings_find_delegation(),
            m::settings_words_delegation(),
        ),
        Setting::new(
            S::Domains,
            "domains-card",
            IconName::Domain,
            m::settings_nav_domains(),
            m::settings_words_domains(),
        ),
        Setting::new(
            S::Domains,
            "catch-all",
            IconName::Inbox,
            m::settings_catchall_title(),
            m::settings_words_catchall(),
        )
        .or("domains-card"),
        Setting::new(
            S::Security,
            "recovery-card",
            IconName::Support,
            m::settings_security_recovery_title(),
            m::settings_words_recovery(),
        ),
        Setting::new(
            S::Security,
            "offline-kit-card",
            IconName::Archive,
            m::offline_kit_title(),
            m::settings_words_offline_kit(),
        ),
        Setting::new(
            S::Security,
            "signin-password",
            IconName::Secure,
            m::settings_security_password_title(),
            m::settings_words_password(),
        ),
        Setting::new(
            S::Security,
            TWO_STEP,
            IconName::Passkey,
            m::settings_find_passkeys(),
            m::settings_words_passkeys(),
        ),
        Setting::new(
            S::Security,
            "sessions-card",
            IconName::System,
            m::settings_security_sessions(),
            m::settings_words_sessions(),
        ),
        Setting::new(
            S::Security,
            "log-card",
            IconName::History,
            m::settings_security_log(),
            m::settings_words_log(),
        ),
        Setting::new(
            S::Privacy,
            "privacy-remote",
            IconName::Image,
            m::settings_security_remote_images(),
            m::settings_words_images(),
        ),
        Setting::new(
            S::Privacy,
            STRIP_TRACKING,
            IconName::Link,
            m::settings_security_strip_tracking(),
            m::settings_words_tracking(),
        ),
        Setting::new(
            S::Privacy,
            SPAM_HEADERS,
            IconName::Spam,
            m::settings_security_spam_headers(),
            m::settings_words_spam(),
        ),
        Setting::new(
            S::Privacy,
            "blocked-senders",
            IconName::BlockPerson,
            m::settings_nav_blocked(),
            m::settings_words_blocked(),
        ),
        Setting::new(
            S::Privacy,
            "keys-card",
            IconName::Passkey,
            m::settings_security_keys_title(),
            m::settings_words_keys(),
        ),
        Setting::new(
            S::Privacy,
            "contact-keys-card",
            IconName::SkeletonKey,
            m::settings_security_contact_keys_row(),
            m::settings_words_contact_keys(),
        ),
        Setting::new(
            S::Account,
            "account-plan",
            IconName::Billing,
            m::settings_account_current_plan(),
            m::settings_words_plan(),
        ),
        Setting::new(
            S::Account,
            "members",
            IconName::Team,
            m::settings_member_title_business(),
            m::settings_words_members(),
        )
        .or("account-plan"),
        Setting::new(
            S::Account,
            "account-delete",
            IconName::Trash,
            m::settings_account_delete_title(),
            m::settings_words_delete(),
        ),
        Setting::new(
            S::Appearance,
            THEME,
            IconName::Appearance,
            m::settings_appearance_colour_mode(),
            m::settings_words_theme(),
        ),
        Setting::new(
            S::Region,
            "region-language-row",
            IconName::Language,
            m::settings_region_language(),
            m::settings_words_language(),
        ),
        Setting::new(
            S::Region,
            "region-zone-row",
            IconName::Domain,
            m::settings_region_time_zone(),
            m::settings_words_time_zone(),
        ),
        Setting::new(
            S::Region,
            "region-date-row",
            IconName::Scheduled,
            m::settings_region_date_format(),
            m::settings_words_date(),
        ),
        Setting::new(
            S::Region,
            TIME_FORMAT,
            IconName::Snoozed,
            m::settings_region_time_format(),
            m::settings_words_time(),
        ),
        Setting::new(
            S::Notify,
            "notify-card",
            IconName::Notifications,
            m::settings_notify_new_mail(),
            m::settings_words_alerts(),
        ),
        Setting::new(
            S::About,
            "about-updates-row",
            IconName::Sync,
            m::settings_about_updates(),
            m::settings_words_updates(),
        ),
    ]
}

pub fn quick(settings: &[Setting]) -> Vec<&Setting> {
    QUICK
        .iter()
        .filter_map(|id| settings.iter().find(|s| s.target == Some(*id)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::data::groups;

    #[test]
    fn every_section_can_be_found() {
        let settings = settings();
        for item in groups().into_iter().flat_map(|g| g.items) {
            assert!(
                settings
                    .iter()
                    .any(|s| nav_section(&s.section) == item.section),
                "{:?} has no entry",
                item.section
            );
        }
    }

    #[test]
    fn quick_picks_all_exist() {
        assert_eq!(quick(&settings()).len(), QUICK.len());
    }
}
