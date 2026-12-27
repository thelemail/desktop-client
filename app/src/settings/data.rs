use thelemail_i18n::m;
use thelemail_ui::icons::{Art, IconName, Morph};

use crate::router::SettingsSection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupId {
    Account,
    Mail,
    App,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub section: SettingsSection,
    pub icon: Art,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    pub items: Vec<Item>,
}

impl GroupId {
    pub fn label(self) -> &'static str {
        match self {
            Self::Account => m::settings_nav_group_account(),
            Self::Mail => m::settings_nav_group_mail(),
            Self::App => m::settings_nav_group_app(),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Mail => "mail",
            Self::App => "app",
        }
    }

    pub fn element_id(self) -> String {
        format!("settings-nav-{}", self.slug())
    }
}

fn item(section: SettingsSection, icon: impl Into<Art>) -> Item {
    Item {
        section,
        icon: icon.into(),
    }
}

pub fn groups() -> Vec<Group> {
    vec![
        Group {
            id: GroupId::Mail,
            items: vec![
                item(SettingsSection::Reading, Morph::Reading),
                item(SettingsSection::Sending, Morph::Sending),
                item(SettingsSection::Collections, Morph::Folder),
                item(SettingsSection::Search, Morph::Search),
                item(SettingsSection::Offline, IconName::Drive),
                item(SettingsSection::Import, Morph::Import),
            ],
        },
        Group {
            id: GroupId::Account,
            items: vec![
                item(SettingsSection::Profile, Morph::Profile),
                item(SettingsSection::Domains, Morph::Domains),
                item(SettingsSection::Security, Morph::Security),
                item(SettingsSection::Privacy, Morph::Privacy),
                item(SettingsSection::Account, Morph::Account),
            ],
        },
        Group {
            id: GroupId::App,
            items: vec![
                item(SettingsSection::Appearance, Morph::Appearance),
                item(SettingsSection::Region, Morph::Region),
                item(SettingsSection::Notify, Morph::Notifications),
                item(SettingsSection::About, IconName::Info),
            ],
        },
    ]
}

pub fn parent(section: &SettingsSection) -> Option<SettingsSection> {
    match section {
        SettingsSection::Addresses => Some(SettingsSection::Profile),
        SettingsSection::Address(_) => Some(SettingsSection::Addresses),
        SettingsSection::Blocked => Some(SettingsSection::Privacy),
        SettingsSection::Domain(_) | SettingsSection::NewDomain => Some(SettingsSection::Domains),
        _ => None,
    }
}

pub fn nav_section(section: &SettingsSection) -> SettingsSection {
    let mut shown = section.clone();
    while let Some(up) = parent(&shown) {
        shown = up;
    }
    shown
}

pub fn has_lede(section: &SettingsSection) -> bool {
    !matches!(
        section,
        SettingsSection::Address(_) | SettingsSection::Domain(_) | SettingsSection::NewDomain
    )
}

pub fn label(section: &SettingsSection) -> &'static str {
    match section {
        SettingsSection::About => m::settings_nav_about(),
        SettingsSection::Account => m::settings_nav_account(),
        SettingsSection::Addresses => m::settings_nav_addresses(),
        SettingsSection::Appearance => m::settings_nav_appearance(),
        SettingsSection::Blocked => m::settings_nav_blocked(),
        SettingsSection::Collections => m::settings_nav_collections(),
        SettingsSection::Domains => m::settings_nav_domains(),
        SettingsSection::Import => m::settings_nav_import(),
        SettingsSection::Notify => m::settings_nav_notify(),
        SettingsSection::Offline => m::desktop_offline_title(),
        SettingsSection::Privacy => m::settings_nav_privacy(),
        SettingsSection::Profile => m::settings_nav_profile(),
        SettingsSection::Reading => m::settings_nav_reading(),
        SettingsSection::Region => m::settings_nav_region(),
        SettingsSection::Search => m::settings_nav_search(),
        SettingsSection::Security => m::settings_nav_signin(),
        SettingsSection::Sending => m::settings_nav_sending(),
        SettingsSection::NewDomain => m::settings_domains_add(),
        SettingsSection::Address(_) | SettingsSection::Domain(_) => m::settings_nav_fallback(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sections() -> Vec<SettingsSection> {
        groups()
            .into_iter()
            .flat_map(|g| g.items.into_iter().map(|i| i.section))
            .collect()
    }

    #[test]
    fn desktop_shows_search_notifications_and_about() {
        let shown = sections();
        assert!(shown.contains(&SettingsSection::Search));
        assert!(shown.contains(&SettingsSection::Notify));
        assert!(shown.contains(&SettingsSection::About));
    }

    #[test]
    fn offline_sits_in_the_mail_group() {
        let mail = groups()
            .into_iter()
            .find(|g| g.id == GroupId::Mail)
            .expect("mail group");
        assert!(
            mail.items
                .iter()
                .any(|i| i.section == SettingsSection::Offline)
        );
    }

    #[test]
    fn every_section_is_listed_once() {
        let shown = sections();
        for (i, s) in shown.iter().enumerate() {
            assert!(!shown[i + 1..].contains(s), "{s:?} listed twice");
        }
        assert_eq!(shown.len(), 15);
    }

    #[test]
    fn sub_pages_highlight_their_parent() {
        assert_eq!(
            nav_section(&SettingsSection::Address("a".into())),
            SettingsSection::Profile
        );
        assert_eq!(
            nav_section(&SettingsSection::Blocked),
            SettingsSection::Privacy
        );
        assert_eq!(
            nav_section(&SettingsSection::NewDomain),
            SettingsSection::Domains
        );
    }
}
