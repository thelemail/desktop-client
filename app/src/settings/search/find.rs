use std::ops::Range;

use icu_normalizer::DecomposingNormalizerBorrowed;

const SHORT: usize = 2;
const SQUEEZE_MIN: usize = 3;

pub struct Fields<'a> {
    pub title: &'a str,
    pub words: &'a str,
    pub section: &'a str,
}

fn fold_char(c: char) -> char {
    let mut buffer = [0; 4];
    let text: &str = c.encode_utf8(&mut buffer);
    let base = DecomposingNormalizerBorrowed::new_nfd()
        .normalize(text)
        .chars()
        .next()
        .unwrap_or(c);
    let mut lower = base.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

fn plain(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                fold_char(c)
            } else {
                ' '
            }
        })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn stem(word: &str) -> &str {
    if word.chars().count() > 3 {
        word.strip_suffix('s').unwrap_or(word)
    } else {
        word
    }
}

fn terms(query: &str) -> Vec<String> {
    plain(query)
        .split_whitespace()
        .map(|word| stem(word).to_owned())
        .collect()
}

fn long(term: &str) -> bool {
    term.chars().count() > SHORT
}

fn contains(field: &str, term: &str) -> bool {
    if long(term) {
        field.contains(term)
    } else {
        field.split(' ').any(|word| word.starts_with(term))
    }
}

fn squeeze(text: &str) -> String {
    text.replace(' ', "")
}

fn score(whole: &str, words: &[String], fields: &Fields) -> Option<f32> {
    let fields = [fields.title, fields.words, fields.section].map(plain);
    if fields[0] == whole {
        return Some(0.0);
    }
    if fields[0].starts_with(whole) {
        return Some(1.0);
    }
    let levels: Option<Vec<usize>> = words
        .iter()
        .map(|word| fields.iter().position(|field| contains(field, word)))
        .collect();
    if let Some(levels) = levels {
        return Some(2.0 + levels.iter().sum::<usize>() as f32 / levels.len() as f32);
    }
    let joined = squeeze(whole);
    if joined.chars().count() < SQUEEZE_MIN {
        return None;
    }
    fields
        .iter()
        .position(|field| squeeze(field).contains(&joined))
        .map(|level| 5.0 + level as f32)
}

pub fn find<'a, T>(query: &str, items: &'a [T], fields: impl Fn(&T) -> Fields<'_>) -> Vec<&'a T> {
    let whole = plain(query);
    let words = terms(query);
    if words.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(f32, &T)> = items
        .iter()
        .filter_map(|item| score(&whole, &words, &fields(item)).map(|rank| (rank, item)))
        .collect();
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    ranked.into_iter().map(|(_, item)| item).collect()
}

pub fn hits(text: &str, query: &str) -> Vec<Range<usize>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let folded: Vec<char> = chars.iter().map(|(_, c)| fold_char(*c)).collect();
    let mut marked = vec![false; chars.len()];
    for term in terms(query) {
        let needle: Vec<char> = term.chars().collect();
        for at in 0..=folded.len().saturating_sub(needle.len()) {
            let starts = at == 0 || !folded[at - 1].is_alphanumeric();
            if folded[at..].starts_with(&needle) && (long(&term) || starts) {
                marked[at..at + needle.len()].fill(true);
            }
        }
    }
    let end = |i: usize| chars.get(i).map_or(text.len(), |(at, _)| *at);
    let mut out: Vec<Range<usize>> = Vec::new();
    for (i, (at, _)) in chars.iter().enumerate() {
        if !marked[i] {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end == *at => last.end = end(i + 1),
            _ => out.push(*at..end(i + 1)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: [[&str; 3]; 5] = [
        ["Signature", "footer sign off", "Writing & sending"],
        [
            "Passkeys and two-step sign-in",
            "2fa mfa totp authenticator security key",
            "Sign-in & recovery",
        ],
        ["Theme", "dark light night mode", "Appearance"],
        ["Default reply address", "reply-to", "Writing & sending"],
        ["Clé de sécurité", "empreinte", "Connexion"],
    ];

    fn titles(query: &str) -> Vec<&'static str> {
        find(query, &ITEMS, |i| Fields {
            title: i[0],
            words: i[1],
            section: i[2],
        })
        .into_iter()
        .map(|i| i[0])
        .collect()
    }

    #[test]
    fn titles_rank_above_words_and_sections() {
        assert_eq!(
            titles("sign"),
            ["Signature", "Passkeys and two-step sign-in"]
        );
        assert_eq!(titles("writing"), ["Signature", "Default reply address"]);
    }

    #[test]
    fn words_match_in_any_order_and_number() {
        assert_eq!(titles("address reply"), ["Default reply address"]);
        assert_eq!(titles("themes"), ["Theme"]);
        assert_eq!(titles("2FA"), ["Passkeys and two-step sign-in"]);
    }

    #[test]
    fn spaces_and_accents_do_not_matter() {
        assert_eq!(titles("pass key"), ["Passkeys and two-step sign-in"]);
        assert_eq!(titles("securite"), ["Clé de sécurité"]);
    }

    #[test]
    fn short_words_only_match_the_start_of_a_word() {
        assert!(titles("ht").is_empty());
        assert_eq!(titles("da"), ["Theme"]);
    }

    #[test]
    fn nothing_typed_finds_nothing() {
        assert!(titles("").is_empty());
        assert!(titles(" - ").is_empty());
        assert!(titles("zzqxv").is_empty());
    }

    #[test]
    fn hits_cover_the_original_letters() {
        let marked = |text: &'static str, query| {
            hits(text, query)
                .into_iter()
                .map(|range| &text[range])
                .collect::<Vec<_>>()
        };
        assert_eq!(marked("Clé de sécurité", "securite"), ["sécurité"]);
        assert_eq!(marked("Signature", "sign"), ["Sign"]);
        assert!(marked("Theme", "").is_empty());
        assert!(marked("Hi", "signature").is_empty());
    }
}
