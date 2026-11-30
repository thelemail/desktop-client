use thelemail_i18n::dates::format_day_utc;
use thelemail_i18n::m;
use thelemail_mime::iso_date;

pub fn fingerprint_hex(hex: &str) -> String {
    let clean: String = hex
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();
    if clean.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = clean.chars().collect();
    let groups: Vec<String> = chars.chunks(4).map(|g| g.iter().collect()).collect();
    if groups.len() <= 1 {
        return groups.concat();
    }
    let mid = groups.len().div_ceil(2);
    format!("{} · {}", groups[..mid].join(" "), groups[mid..].join(" "))
}

pub fn key_id_hex(fingerprint_hex: &str) -> String {
    let clean: String = fingerprint_hex
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase();
    match clean.len() {
        64 => clean[..16].to_owned(),
        40 => clean[24..].to_owned(),
        _ => clean,
    }
}

pub fn day(millis: i64) -> String {
    format_day_utc(millis)
}

pub fn verified_at(millis: i64, version: u64) -> String {
    format!("{} · v{version}", day(millis))
}

pub fn iso_millis(millis: i64) -> String {
    let seconds = iso_date(millis.div_euclid(1000));
    let base = seconds.strip_suffix(".000Z").unwrap_or(&seconds);
    format!("{base}.{:03}Z", millis.rem_euclid(1000))
}

pub fn relative(from_millis: i64, now_millis: i64) -> String {
    let elapsed = u64::try_from(now_millis.saturating_sub(from_millis)).unwrap_or(0);
    let seconds = elapsed.saturating_add(500) / 1000;
    if seconds < 60 {
        return m::trust_just_now().to_owned();
    }
    let minutes = (seconds + 30) / 60;
    if minutes < 60 {
        return m::trust_minutes_ago(minutes);
    }
    let hours = (minutes + 30) / 60;
    if hours < 24 {
        return m::trust_hours_ago(hours);
    }
    m::trust_days_ago((hours + 12) / 24)
}

pub fn domain_of(address: &str) -> &str {
    address.rfind('@').map_or(address, |at| &address[at + 1..])
}

#[cfg(test)]
mod tests {
    use thelemail_i18n::{Locale, set_locale};

    use super::*;

    #[test]
    fn fingerprints_split_into_two_halves_of_groups() {
        assert_eq!(
            fingerprint_hex(&"ab".repeat(20)),
            "ABAB ABAB ABAB ABAB ABAB · ABAB ABAB ABAB ABAB ABAB"
        );
        assert_eq!(fingerprint_hex("abc"), "ABC");
        assert_eq!(fingerprint_hex(" "), "");
        assert_eq!(fingerprint_hex("aaaabbbbc"), "AAAA BBBB · C");
    }

    #[test]
    fn key_ids_follow_the_key_version() {
        let v6 = format!("{}{}", "1".repeat(16), "2".repeat(48));
        assert_eq!(key_id_hex(&v6), "1".repeat(16));
        let v4 = format!("{}{}", "3".repeat(24), "4".repeat(16));
        assert_eq!(key_id_hex(&v4), "4".repeat(16));
    }

    #[test]
    fn days_and_instants_are_utc() {
        set_locale(Locale::En);
        assert_eq!(day(1_790_856_000_000), "01 Oct 2026");
        assert_eq!(verified_at(1_790_856_000_000, 3), "01 Oct 2026 · v3");
        assert_eq!(iso_millis(1_790_856_000_042), "2026-10-01T12:00:00.042Z");
    }

    #[test]
    fn relative_time_rounds_like_the_web() {
        set_locale(Locale::En);
        let now = 10_000_000_000;
        assert_eq!(relative(now - 59_400, now), "just now");
        assert_eq!(relative(now + 5_000, now), "just now");
        assert_eq!(relative(now - 89_000, now), m::trust_minutes_ago(1));
        assert_eq!(relative(now - 90_000, now), m::trust_minutes_ago(2));
        assert_eq!(relative(now - 3 * 86_400_000, now), m::trust_days_ago(3));
    }
}
