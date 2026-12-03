use std::ops::Range;

use whatlang::{Detector, Lang};

use crate::model::{Doc, Kind, OBJECT};
use crate::outline::{Outline, utf8_offset};
use crate::tree;

const MIN_LETTERS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    En,
    De,
    Fr,
    Pt,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::De => "de",
            Language::Fr => "fr",
            Language::Pt => "pt",
        }
    }

    pub fn parse(tag: &str) -> Option<Self> {
        let primary = tag.split(['-', '_']).next()?.to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Language::En),
            "de" => Some(Language::De),
            "fr" => Some(Language::Fr),
            "pt" => Some(Language::Pt),
            _ => None,
        }
    }

    fn default_tag(self) -> &'static str {
        match self {
            Language::Pt => "pt-PT",
            other => other.code(),
        }
    }

    fn from_whatlang(lang: Lang) -> Option<Self> {
        match lang {
            Lang::Eng => Some(Language::En),
            Lang::Deu => Some(Language::De),
            Lang::Fra => Some(Language::Fr),
            Lang::Por => Some(Language::Pt),
            _ => None,
        }
    }
}

pub fn detect(text: &str) -> Option<Language> {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    if letters < MIN_LETTERS {
        return None;
    }
    let detector = Detector::with_allowlist(vec![Lang::Eng, Lang::Deu, Lang::Fra, Lang::Por]);
    let info = detector.detect(text)?;
    if !info.is_reliable() {
        return None;
    }
    Language::from_whatlang(info.lang())
}

pub fn tag_for(language: Language, preferred: &[String]) -> String {
    preferred
        .iter()
        .find(|tag| Language::parse(tag) == Some(language))
        .map(|tag| normalize(tag))
        .unwrap_or_else(|| language.default_tag().to_owned())
}

pub fn choose_tag(
    paragraph: &str,
    document: Option<Language>,
    fallback: Language,
    preferred: &[String],
) -> String {
    let language = detect(paragraph).or(document).unwrap_or(fallback);
    tag_for(language, preferred)
}

fn normalize(tag: &str) -> String {
    let mut parts = tag.split(['-', '_', '.', '@']);
    let primary = parts.next().unwrap_or_default().to_ascii_lowercase();
    match parts
        .next()
        .filter(|r| r.len() == 2 && r.chars().all(|c| c.is_ascii_alphabetic()))
    {
        Some(region) => format!("{primary}-{}", region.to_ascii_uppercase()),
        None => primary,
    }
}

pub fn best_match(tag: &str, available: &[String]) -> Option<String> {
    let want = normalize(tag);
    let language = Language::parse(&want)?;
    let by_norm = |target: &str| available.iter().find(|a| normalize(a) == target).cloned();
    by_norm(&want)
        .or_else(|| by_norm(language.default_tag()))
        .or_else(|| by_norm(language.code()))
        .or_else(|| {
            available
                .iter()
                .find(|a| Language::parse(a) == Some(language))
                .cloned()
        })
}

pub fn utf8_range(text: &str, start16: usize, len16: usize) -> Range<usize> {
    utf8_offset(text, start16)..utf8_offset(text, start16 + len16)
}

fn chunk(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = text[..range.start]
        .rfind(char::is_whitespace)
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    let end = text[range.end..]
        .find(char::is_whitespace)
        .map_or(text.len(), |i| range.end + i);
    start..end
}

pub fn worth_flagging(text: &str, range: &Range<usize>) -> bool {
    let Some(word) = text.get(range.clone()) else {
        return false;
    };
    if word.is_empty() || word.contains(OBJECT) || word.chars().any(|c| c.is_numeric()) {
        return false;
    }
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return false;
    }
    let around = &text[chunk(text, range)];
    let lower = around.to_ascii_lowercase();
    !(around.contains('@')
        || lower.contains("://")
        || lower
            .trim_start_matches(|c: char| !c.is_alphanumeric())
            .starts_with("www."))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellLeaf {
    pub key: u64,
    pub text: String,
    pub skip: Vec<Range<usize>>,
}

pub fn spell_leaves(doc: &Doc, outline: &Outline) -> Vec<SpellLeaf> {
    outline
        .leaves()
        .iter()
        .filter(|leaf| {
            (1..leaf.path.len()).all(|depth| {
                !matches!(
                    tree::kind(doc.children(), &leaf.path[..depth]),
                    Some(Kind::Signature | Kind::Quote)
                )
            })
        })
        .filter(|leaf| leaf.text().chars().any(char::is_alphabetic))
        .map(|leaf| SpellLeaf {
            key: leaf.key(),
            text: leaf.text().to_owned(),
            skip: leaf
                .para
                .content
                .runs()
                .filter(|(_, marks)| marks.link.is_some())
                .map(|(range, _)| range)
                .collect(),
        })
        .collect()
}

pub fn flagged(leaf: &SpellLeaf, range: &Range<usize>) -> bool {
    worth_flagging(&leaf.text, range)
        && !leaf
            .skip
            .iter()
            .any(|skip| skip.start < range.end && range.start < skip.end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn detects_the_four_languages_in_ordinary_sentences() {
        assert_eq!(
            detect("I will send the report tomorrow morning after the meeting with the team."),
            Some(Language::En)
        );
        assert_eq!(
            detect("Ich schicke dir den Bericht morgen früh nach dem Treffen mit dem Team."),
            Some(Language::De)
        );
        assert_eq!(
            detect("Je t'envoie le rapport demain matin après la réunion avec l'équipe."),
            Some(Language::Fr)
        );
        assert_eq!(
            detect("Envio-te o relatório amanhã de manhã depois da reunião com a equipa."),
            Some(Language::Pt)
        );
    }

    #[test]
    fn short_text_is_left_to_the_fallback() {
        assert_eq!(detect("Hallo Anna,"), None);
        assert_eq!(choose_tag("Hallo Anna,", None, Language::Fr, &[]), "fr");
        assert_eq!(
            choose_tag("Hallo Anna,", Some(Language::De), Language::Fr, &[]),
            "de"
        );
    }

    #[test]
    fn region_comes_from_the_system_languages() {
        let preferred = tags(&["en-GB", "pt_BR", "de"]);
        assert_eq!(tag_for(Language::En, &preferred), "en-GB");
        assert_eq!(tag_for(Language::Pt, &preferred), "pt-BR");
        assert_eq!(tag_for(Language::De, &preferred), "de");
        assert_eq!(tag_for(Language::Fr, &preferred), "fr");
        assert_eq!(tag_for(Language::Pt, &[]), "pt-PT");
        assert_eq!(tag_for(Language::En, &tags(&["en_US.UTF-8"])), "en-US");
    }

    #[test]
    fn best_match_prefers_exact_then_default_then_any() {
        let mac = tags(&["en", "en_GB", "de", "fr", "pt_BR", "pt_PT"]);
        assert_eq!(best_match("en-GB", &mac).as_deref(), Some("en_GB"));
        assert_eq!(best_match("en-AU", &mac).as_deref(), Some("en"));
        assert_eq!(best_match("pt", &mac).as_deref(), Some("pt_PT"));
        assert_eq!(best_match("pt-BR", &mac).as_deref(), Some("pt_BR"));
        let win = tags(&["en-US", "de-DE", "fr-FR", "pt-BR"]);
        assert_eq!(best_match("de", &win).as_deref(), Some("de-DE"));
        assert_eq!(best_match("pt-PT", &win).as_deref(), Some("pt-BR"));
        assert_eq!(best_match("fr-CA", &win).as_deref(), Some("fr-FR"));
        assert_eq!(best_match("es", &win), None);
        assert_eq!(best_match("de", &tags(&["en-US"])), None);
    }

    #[test]
    fn maps_utf16_ranges_onto_utf8() {
        let text = "Grüße 😀 Tesst";
        let start16 = "Grüße 😀 ".encode_utf16().count();
        let range = utf8_range(text, start16, 5);
        assert_eq!(&text[range], "Tesst");
    }

    #[test]
    fn skips_addresses_links_numbers_and_acronyms() {
        let check = |text: &str, word: &str| {
            let start = text.find(word).unwrap();
            worth_flagging(text, &(start..start + word.len()))
        };
        assert!(check("Thnaks for the note", "Thnaks"));
        assert!(!check("write to orla@thelemial.test today", "thelemial"));
        assert!(!check("see https://exmaple.test/page", "exmaple"));
        assert!(!check("see www.exmaple.test", "exmaple"));
        assert!(!check("(www.exmaple.test)", "exmaple"));
        assert!(!check("order A12b arrived", "A12b"));
        assert!(!check("the NATOO summit", "NATOO"));
        assert!(check("I went", "I"));
        assert!(!check("a \u{FFFC} b", "\u{FFFC}"));
    }

    #[test]
    fn signature_quote_and_link_text_is_not_checked() {
        let mut editor = crate::Editor::new(Doc::default());
        editor.set_html(
            "<p>Helo <a href=\"https://a.test\">Linkk</a></p><blockquote><p>Quotd</p></blockquote><div data-thelemail-signature=\"1\"><p>Signd</p></div><p>42</p>",
        );
        let leaves = spell_leaves(editor.doc(), editor.outline());
        assert_eq!(leaves.len(), 1);
        let leaf = &leaves[0];
        assert_eq!(leaf.text, "Helo Linkk");
        assert!(flagged(leaf, &(0..4)));
        assert!(!flagged(leaf, &(5..10)));
    }
}
