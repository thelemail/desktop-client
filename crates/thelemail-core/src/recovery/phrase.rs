use bip39::Language;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const WORDS: usize = 24;
pub const OLDER_WORDS: usize = 12;

pub fn clean_word(raw: &str) -> String {
    raw.to_lowercase()
        .chars()
        .filter(char::is_ascii_lowercase)
        .collect()
}

fn tokens(text: &str) -> Vec<Zeroizing<String>> {
    let lower = Zeroizing::new(text.to_lowercase());
    lower
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .map(|t| Zeroizing::new(t.to_owned()))
        .collect()
}

pub fn count(text: &str) -> usize {
    tokens(text).len()
}

pub fn inserted<'a>(before: &str, after: &'a str) -> &'a str {
    let prefix: usize = before
        .chars()
        .zip(after.chars())
        .take_while(|(a, b)| a == b)
        .map(|(_, b)| b.len_utf8())
        .sum();
    let room = before.len().min(after.len()) - prefix;
    let suffix: usize = before[prefix..]
        .chars()
        .rev()
        .zip(after[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(_, b)| b.len_utf8())
        .scan(0, |total, len| {
            *total += len;
            (*total <= room).then_some(len)
        })
        .sum();
    &after[prefix..after.len() - suffix]
}

pub fn spread(words: &mut [Zeroizing<String>], at: usize, pasted: &str) -> Option<usize> {
    let last = words.len().checked_sub(1)?;
    let tokens = tokens(pasted);
    if tokens.len() < 2 {
        return None;
    }
    let start = if tokens.len() == words.len() {
        0
    } else {
        at.min(last)
    };
    for (slot, token) in words[start..].iter_mut().zip(tokens.iter()) {
        slot.clone_from(token);
    }
    Some((start + tokens.len() - 1).min(last))
}

pub fn is_bad_word(word: &str) -> bool {
    let word = word.trim().to_lowercase();
    !word.is_empty() && Language::English.find_word(&word).is_none()
}

pub fn join(words: &[Zeroizing<String>]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::new());
    for word in words {
        let word = word.trim();
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().flat_map(char::to_lowercase));
    }
    out
}

pub fn is_valid(phrase: &str, count: usize) -> bool {
    let words: Vec<&str> = phrase.split(' ').collect();
    if words.len() != count || !matches!(count, 12 | 24) {
        return false;
    }
    let mut bits = Zeroizing::new([0u8; 33]);
    for (i, word) in words.iter().enumerate() {
        let Some(index) = Language::English.find_word(word) else {
            return false;
        };
        for b in 0..11 {
            if index & (1 << (10 - b)) != 0 {
                let at = i * 11 + b;
                bits[at / 8] |= 0x80 >> (at % 8);
            }
        }
    }
    let entropy = count * 4 / 3;
    let spare = 8 - count / 3;
    bits[entropy] >> spare == Sha256::digest(&bits[..entropy])[0] >> spare
}

pub fn is_complete(phrase: &str) -> bool {
    [WORDS, OLDER_WORDS]
        .into_iter()
        .any(|count| is_valid(phrase, count))
}

pub const QUIZ: usize = 3;

pub fn quiz(words: usize) -> Vec<usize> {
    let mut picked = rand::seq::index::sample(&mut rand::rngs::OsRng, words, QUIZ).into_vec();
    picked.sort_unstable();
    picked
}

pub fn answered(word: &str, answer: &str) -> bool {
    answer.trim().to_lowercase() == word
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_quiz_asks_three_distinct_words_in_order() {
        for _ in 0..50 {
            let picked = quiz(WORDS);
            assert_eq!(picked.len(), QUIZ);
            assert!(picked.windows(2).all(|w| w[0] < w[1]));
            assert!(picked.iter().all(|&i| i < WORDS));
        }
    }

    #[test]
    fn quiz_answers_ignore_case_and_spaces() {
        assert!(answered("ranch", " Ranch "));
        assert!(!answered("ranch", "ranc"));
    }

    use super::*;

    const VALID: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const SECOND: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    fn grid(words: &[&str]) -> [Zeroizing<String>; OLDER_WORDS] {
        std::array::from_fn(|i| Zeroizing::new(words.get(i).copied().unwrap_or("").to_owned()))
    }

    fn plain(words: &[Zeroizing<String>; OLDER_WORDS]) -> Vec<&str> {
        words.iter().map(|w| w.as_str()).collect()
    }

    #[test]
    fn known_vectors_pass_and_a_bad_checksum_fails() {
        assert!(is_valid(VALID, OLDER_WORDS));
        assert!(is_valid(SECOND, OLDER_WORDS));
        assert!(!is_valid(&VALID.replace("about", "abandon"), OLDER_WORDS));
        assert!(!is_valid(&VALID.replace("about", "zzzz"), OLDER_WORDS));
        assert!(!is_valid("abandon about", OLDER_WORDS));
    }

    #[test]
    fn a_long_phrase_needs_its_own_checksum() {
        let zeros = format!("{}art", "abandon ".repeat(23));
        let ones = format!("{}vote", "zoo ".repeat(23));
        assert!(is_valid(&zeros, WORDS));
        assert!(is_valid(&ones, WORDS));
        assert!(!is_valid(&zeros.replace("art", "about"), WORDS));
        assert!(!is_valid(&zeros, OLDER_WORDS));
        assert!(!is_valid(VALID, WORDS));
    }

    #[test]
    fn both_lengths_are_complete() {
        assert!(is_complete(VALID));
        assert!(is_complete(&format!("{}art", "abandon ".repeat(23))));
        assert!(!is_complete("abandon about"));
    }

    #[test]
    fn typing_keeps_only_letters() {
        assert_eq!(clean_word(" Ab1an-DON "), "abandon");
        assert_eq!(clean_word("ÉCOLE"), "cole");
    }

    #[test]
    fn a_full_paste_fills_from_the_first_cell() {
        let mut words = grid(&[]);
        let last = spread(&mut words, 5, &SECOND.to_uppercase().replace(' ', "\n"));
        assert_eq!(last, Some(11));
        assert_eq!(plain(&words).join(" "), SECOND);
    }

    #[test]
    fn a_partial_paste_fills_from_the_current_cell() {
        let mut words = grid(&["one"]);
        assert_eq!(spread(&mut words, 3, "1. legal 2. winner, thank"), Some(5));
        assert_eq!(
            &plain(&words)[..7],
            ["one", "", "", "legal", "winner", "thank", ""]
        );
        assert_eq!(spread(&mut words, 10, "a b c d"), Some(11));
        assert_eq!(&plain(&words)[10..], ["a", "b"]);
        assert_eq!(spread(&mut words, 0, "single"), None);
    }

    #[test]
    fn only_the_pasted_text_is_taken() {
        assert_eq!(inserted("rent", "rentguard rent"), "guard rent");
        assert_eq!(inserted("rent", "guard rentrent"), "guard rent");
        assert_eq!(inserted("", "a b"), "a b");
        assert_eq!(inserted("aa", "aaa"), "a");
        assert_eq!(inserted("éa", "éb a"), "b ");
    }

    #[test]
    fn only_unknown_words_are_marked() {
        assert!(is_bad_word("abandom"));
        assert!(!is_bad_word(" Abandon "));
        assert!(!is_bad_word(""));
    }

    #[test]
    fn joining_matches_the_web_phrase() {
        let words = grid(&[
            " Legal", "winner ", "thank", "year", "wave", "sausage", "worth", "useful", "legal",
            "winner", "thank", "yellow",
        ]);
        assert_eq!(join(&words).as_str(), SECOND);
        assert!(is_valid(&join(&words), OLDER_WORDS));
    }
}
