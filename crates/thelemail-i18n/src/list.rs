use crate::Locale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListType {
    Conjunction,
    Disjunction,
}

fn last_joiner(locale: Locale, kind: ListType, items: usize) -> &'static str {
    let serial = items > 2;
    match (locale, kind) {
        (Locale::En, ListType::Conjunction) if serial => ", and ",
        (Locale::En, ListType::Conjunction) => " and ",
        (Locale::En, ListType::Disjunction) if serial => ", or ",
        (Locale::En, ListType::Disjunction) => " or ",
        (Locale::De, ListType::Conjunction) => " und ",
        (Locale::De, ListType::Disjunction) => " oder ",
        (Locale::Fr, ListType::Conjunction) => " et ",
        (Locale::Fr, ListType::Disjunction) => " ou ",
        (Locale::Pt, ListType::Conjunction) => " e ",
        (Locale::Pt, ListType::Disjunction) => " ou ",
    }
}

pub fn format_list_in<S: AsRef<str>>(locale: Locale, kind: ListType, items: &[S]) -> String {
    match items {
        [] => String::new(),
        [only] => only.as_ref().to_owned(),
        [head @ .., last] => {
            let head: Vec<&str> = head.iter().map(AsRef::as_ref).collect();
            format!(
                "{}{}{}",
                head.join(", "),
                last_joiner(locale, kind, items.len()),
                last.as_ref()
            )
        }
    }
}

pub fn format_list<S: AsRef<str>>(kind: ListType, items: &[S]) -> String {
    format_list_in(crate::locale(), kind, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_intl_list_format_from_the_web() {
        let raw = include_str!("../../../fixtures/i18n/lists.json");
        let cases: Vec<serde_json::Value> = serde_json::from_str(raw).unwrap();
        for case in &cases {
            let tag = case["tag"].as_str().unwrap();
            let locale = Locale::ALL
                .into_iter()
                .find(|l| l.language_tag() == tag)
                .unwrap();
            let kind = match case["type"].as_str().unwrap() {
                "conjunction" => ListType::Conjunction,
                _ => ListType::Disjunction,
            };
            let items: Vec<String> = serde_json::from_value(case["items"].clone()).unwrap();
            assert_eq!(
                format_list_in(locale, kind, &items),
                case["text"].as_str().unwrap(),
                "{tag} {kind:?} {items:?}"
            );
        }
        assert_eq!(cases.len(), 40);
    }
}
