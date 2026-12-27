use crate::button::Fill;
use crate::icons::IconName;
use crate::tokens::ColorToken;

use ColorToken as T;
use Fill::Token;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BadgeTone {
    #[default]
    Neutral,
    Success,
    Warning,
    Danger,
    Info,
    Brand,
    Caution,
    Raised,
}

impl BadgeTone {
    pub const ALL: [Self; 8] = [
        Self::Neutral,
        Self::Success,
        Self::Warning,
        Self::Danger,
        Self::Info,
        Self::Brand,
        Self::Caution,
        Self::Raised,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeStatus {
    Neutral,
    Success,
    Warning,
    Danger,
    Info,
}

impl BadgeStatus {
    pub const ALL: [Self; 5] = [
        Self::Success,
        Self::Warning,
        Self::Danger,
        Self::Info,
        Self::Neutral,
    ];

    pub fn icon(self) -> IconName {
        match self {
            Self::Success => IconName::Check,
            Self::Warning => IconName::Warning,
            Self::Danger => IconName::Error,
            Self::Info => IconName::Info,
            Self::Neutral => IconName::Remove,
        }
    }

    pub fn tone(self) -> BadgeTone {
        match self {
            Self::Success => BadgeTone::Success,
            Self::Warning => BadgeTone::Warning,
            Self::Danger => BadgeTone::Danger,
            Self::Info => BadgeTone::Info,
            Self::Neutral => BadgeTone::Neutral,
        }
    }
}

pub fn look(tone: BadgeTone) -> (Fill, Fill) {
    match tone {
        BadgeTone::Neutral => (Token(T::BgSunken), Token(T::FgMuted)),
        BadgeTone::Success => (Token(T::Success100), Token(T::Success700)),
        BadgeTone::Warning => (Token(T::Warning100), Token(T::Warning700)),
        BadgeTone::Danger => (Token(T::Danger100), Token(T::Danger700)),
        BadgeTone::Info => (Token(T::Info100), Token(T::Info700)),
        BadgeTone::Brand => (Token(T::Pine100), Token(T::Pine700)),
        BadgeTone::Caution => (Token(T::Brass100), Token(T::Brass700)),
        BadgeTone::Raised => (Token(T::Surface), Token(T::Pine700)),
    }
}

pub fn mark(tone: BadgeTone) -> Fill {
    match tone {
        BadgeTone::Success => Token(T::Success500),
        BadgeTone::Warning => Token(T::Warning500),
        BadgeTone::Danger => Token(T::Danger500),
        BadgeTone::Info => Token(T::Info500),
        BadgeTone::Neutral | BadgeTone::Brand | BadgeTone::Caution | BadgeTone::Raised => {
            look(tone).1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tone_pairs_a_pale_fill_with_its_dark_ink() {
        for tone in BadgeTone::ALL {
            let (bg, fg) = look(tone);
            assert_ne!(bg, fg, "{tone:?}");
            assert!(matches!(fg, Token(_)), "{tone:?}");
        }
    }

    #[test]
    fn neutral_sinks_into_the_page() {
        assert_eq!(look(BadgeTone::Neutral).0, Token(T::BgSunken));
    }

    #[test]
    fn a_status_never_borrows_another_status_icon() {
        let icons: Vec<_> = BadgeStatus::ALL.iter().map(|s| s.icon()).collect();
        for (i, icon) in icons.iter().enumerate() {
            assert!(!icons[i + 1..].contains(icon));
        }
        assert_eq!(BadgeStatus::Danger.icon(), IconName::Error);
        assert_ne!(BadgeStatus::Danger.icon(), IconName::Check);
    }
}
