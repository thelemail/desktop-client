fn label_ok(label: &str) -> bool {
    let bytes = label.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        && bytes.first() != Some(&b'-')
        && bytes.last() != Some(&b'-')
}

fn shaped(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|l| label_ok(l))
        && !labels
            .last()
            .is_some_and(|tld| tld.bytes().all(|b| b.is_ascii_digit()))
}

fn bare(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"))
        .unwrap_or(&lower);
    let host = rest.split('/').next().unwrap_or_default();
    host.strip_suffix('.').unwrap_or(host).to_owned()
}

pub fn domain_from_input(raw: &str) -> Option<String> {
    let bare = bare(raw);
    if bare.is_empty()
        || bare
            .chars()
            .any(|c| matches!(c, '@' | ':' | '?' | '#' | '[' | ']') || c.is_whitespace())
    {
        return None;
    }
    let url = url::Url::parse(&format!("http://{bare}")).ok()?;
    let host = url.host_str()?;
    shaped(host).then(|| host.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_matches_the_web_normaliser() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../fixtures/domains/cases.json"))
                .expect("fixture");
        let inputs: Vec<(String, String)> =
            serde_json::from_value(fixture["inputs"].clone()).expect("inputs");
        assert!(inputs.len() > 40);
        for (raw, want) in inputs {
            assert_eq!(domain_from_input(&raw).unwrap_or_default(), want, "{raw:?}");
        }
    }
}
