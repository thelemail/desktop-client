use thelemail_i18n::m;
use thelemail_ui::icons::IconName;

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
    pub icon: IconName,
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

fn item(section: SettingsSection, icon: IconName) -> Item {
    Item { section, icon }
}

pub fn groups() -> Vec<Group> {
    vec![
        Group {
            id: GroupId::Account,
            items: vec![
                item(SettingsSection::Profile, IconName::User),
                item(SettingsSection::Addresses, IconName::At),
                item(SettingsSection::Domains, IconName::EarthEurope),
                item(SettingsSection::Account, IconName::CreditCard),
                item(SettingsSection::Security, IconName::ShieldCheck),
            ],
        },
        Group {
            id: GroupId::Mail,
            items: vec![
                item(SettingsSection::Sending, IconName::PaperPlane),
                item(SettingsSection::Reading, IconName::EnvelopeOpen),
                item(SettingsSection::Offline, IconName::HardDrive),
                item(SettingsSection::Search, IconName::MagnifyingGlass),
                item(SettingsSection::Collections, IconName::FolderTree),
                item(SettingsSection::Blocked, IconName::UserXmark),
                item(SettingsSection::Import, IconName::Upload),
            ],
        },
        Group {
            id: GroupId::App,
            items: vec![
                item(SettingsSection::Notify, IconName::Bell),
                item(SettingsSection::Region, IconName::Globe),
                item(SettingsSection::Appearance, IconName::Palette),
                item(SettingsSection::About, IconName::CircleInfo),
            ],
        },
    ]
}

pub fn nav_section(section: &SettingsSection) -> SettingsSection {
    match section {
        SettingsSection::Address(_) => SettingsSection::Addresses,
        SettingsSection::Domain(_) | SettingsSection::NewDomain => SettingsSection::Domains,
        other => other.clone(),
    }
}

pub fn label(section: &SettingsSection) -> &'static str {
    match nav_section(section) {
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
        SettingsSection::Profile => m::settings_nav_profile(),
        SettingsSection::Reading => m::settings_nav_reading(),
        SettingsSection::Region => m::settings_nav_region(),
        SettingsSection::Search => m::settings_nav_search(),
        SettingsSection::Security => m::settings_nav_security(),
        SettingsSection::Sending => m::settings_nav_sending(),
        SettingsSection::Address(_) | SettingsSection::Domain(_) | SettingsSection::NewDomain => {
            m::settings_nav_fallback()
        }
    }
}

pub fn domain_of(email: &str) -> &str {
    email.split_once('@').map_or("", |(_, domain)| domain)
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
        assert_eq!(shown.len(), 16);
    }

    #[test]
    fn sub_pages_highlight_their_parent() {
        assert_eq!(
            nav_section(&SettingsSection::Address("a".into())),
            SettingsSection::Addresses
        );
        assert_eq!(
            nav_section(&SettingsSection::NewDomain),
            SettingsSection::Domains
        );
    }

    #[test]
    fn the_footer_domain_comes_from_the_address() {
        assert_eq!(domain_of("orla@temail.org"), "temail.org");
        assert_eq!(domain_of("broken"), "");
    }
}
