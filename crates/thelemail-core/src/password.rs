use std::collections::HashSet;
use std::sync::OnceLock;

pub const MIN_LENGTH: usize = 12;

const COMMON: &str = include_str!("common-passwords.txt");

fn common() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| COMMON.lines().filter(|l| !l.is_empty()).collect())
}

pub fn length(password: &str) -> usize {
    password.chars().count()
}

pub fn is_common(password: &str) -> bool {
    common().contains(password.to_lowercase().as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Requirements {
    pub long_enough: bool,
    pub uncommon: bool,
}

impl Requirements {
    pub fn of(password: &str) -> Self {
        Self {
            long_enough: length(password) >= MIN_LENGTH,
            uncommon: !password.is_empty() && !is_common(password),
        }
    }

    pub fn all_met(self) -> bool {
        self.long_enough && self.uncommon
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Strength {
    None,
    Weak,
    Short,
    Good,
    Strong,
}

impl Strength {
    pub fn score(self) -> usize {
        match self {
            Self::None => 0,
            Self::Weak => 1,
            Self::Short => 2,
            Self::Good => 3,
            Self::Strong => 4,
        }
    }
}

pub fn strength(password: &str) -> Strength {
    if password.is_empty() {
        return Strength::None;
    }
    let length = length(password);
    if length < MIN_LENGTH {
        return if length < 8 {
            Strength::Weak
        } else {
            Strength::Short
        };
    }
    if is_common(password) {
        return Strength::Weak;
    }
    let classes = [
        password.chars().any(|c| c.is_ascii_lowercase()),
        password.chars().any(|c| c.is_ascii_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .into_iter()
    .filter(|&on| on)
    .count();
    if length >= 16 || classes >= 3 {
        Strength::Strong
    } else {
        Strength::Good
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmation {
    Empty,
    Typing,
    Matches,
    Mismatch,
}

pub fn confirmation(password: &str, confirm: &str) -> Confirmation {
    if confirm.is_empty() {
        Confirmation::Empty
    } else if confirm == password {
        Confirmation::Matches
    } else if password.starts_with(confirm) {
        Confirmation::Typing
    } else {
        Confirmation::Mismatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_counts_characters_not_bytes() {
        assert_eq!(length("ééé"), 3);
        assert!(!Requirements::of("ééééééééééé").long_enough);
        assert!(Requirements::of("éééééééééééé").long_enough);
    }

    #[test]
    fn common_passwords_are_refused_in_any_case() {
        assert!(is_common("ABCDEFGHIJKL"));
        assert!(!Requirements::of("000000000000").uncommon);
        assert!(!Requirements::of("").uncommon);
        assert!(Requirements::of("a long and sturdy passphrase").all_met());
    }

    #[test]
    fn strength_follows_the_web_meter() {
        assert_eq!(strength(""), Strength::None);
        assert_eq!(strength("abc"), Strength::Weak);
        assert_eq!(strength("abcdefghi"), Strength::Short);
        assert_eq!(strength("abcdefghijkl"), Strength::Weak);
        assert_eq!(strength("bcdfghjkmnpq"), Strength::Good);
        assert_eq!(strength("abcdefghijK1"), Strength::Strong);
        assert_eq!(strength("abcdefghijklmnop"), Strength::Strong);
    }

    #[test]
    fn a_confirmation_is_wrong_only_once_it_diverges() {
        assert_eq!(confirmation("secret", ""), Confirmation::Empty);
        assert_eq!(confirmation("secret", "sec"), Confirmation::Typing);
        assert_eq!(confirmation("secret", "secret"), Confirmation::Matches);
        assert_eq!(confirmation("secret", "sex"), Confirmation::Mismatch);
        assert_eq!(confirmation("secret", "secrets"), Confirmation::Mismatch);
    }
}
