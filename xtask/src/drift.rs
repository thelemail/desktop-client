use std::path::Path;

use serde_json::{Map, Value};

use crate::{i18n, read, tokens};

const WEB_MESSAGES: &str = "packages/core/messages";
const WEB_STYLES: &str = "packages/core/src/styles";
const WEB_ROOTS: &str = "trust-roots";
const ROOTS: &str = "crates/thelemail-core/roots";
const ROOT_FILES: [&str; 3] = [
    "directory-signing-key.asc",
    "official-sender.json",
    "tlog-policy.json",
];

pub fn run(root: &Path, web: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for locale in i18n::LOCALES {
        let name = format!("{locale}.json");
        let ours = object(&root.join(i18n::MESSAGES_DIR).join(&name))?;
        let theirs = object(&web.join(WEB_MESSAGES).join(&name))?;
        out.extend(
            changed(&ours, &theirs)
                .into_iter()
                .map(|key| format!("{}/{name}: {key}", i18n::MESSAGES_DIR)),
        );
    }
    for name in [
        tokens::TOKENS_CSS,
        tokens::SHAPES_CSS,
        tokens::TYPE_CSS,
        tokens::FONTS_CSS,
    ] {
        let ours = read(&root.join(tokens::STYLES_DIR).join(name))?;
        let theirs = read(&web.join(WEB_STYLES).join(name))?;
        out.extend(
            changed_lines(&ours, &theirs)
                .into_iter()
                .map(|line| format!("{}/{name}: {line}", tokens::STYLES_DIR)),
        );
    }
    for name in ROOT_FILES {
        if read(&root.join(ROOTS).join(name))? != read(&web.join(WEB_ROOTS).join(name))? {
            out.push(format!("{ROOTS}/{name}"));
        }
    }
    Ok(out)
}

fn object(path: &Path) -> Result<Map<String, Value>, String> {
    serde_json::from_str(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))
}

fn changed(ours: &Map<String, Value>, theirs: &Map<String, Value>) -> Vec<String> {
    ours.iter()
        .filter(|(key, value)| theirs.get(*key).is_some_and(|other| other != *value))
        .map(|(key, _)| key.clone())
        .collect()
}

fn changed_lines(ours: &str, theirs: &str) -> Vec<String> {
    let only = |a: &str, b: &str, sign: char| -> Vec<String> {
        let other: Vec<&str> = b.lines().map(str::trim).collect();
        a.lines()
            .map(str::trim)
            .filter(|line| !other.contains(line))
            .map(|line| format!("{sign} {line}"))
            .collect()
    };
    let mut out = only(ours, theirs, '-');
    out.extend(only(theirs, ours, '+'));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_only_shared_messages_that_differ() {
        let ours = serde_json::json!({"a": "A", "b": "B", "own": "x"});
        let theirs = serde_json::json!({"a": "A", "b": "C", "other": "y"});
        assert_eq!(
            changed(ours.as_object().unwrap(), theirs.as_object().unwrap()),
            ["b"]
        );
    }

    #[test]
    fn reports_lines_from_both_sides() {
        assert_eq!(
            changed_lines("--a: 1px;\n--b: 2px;", "  --a: 1px;\n--b: 3px;"),
            ["- --b: 2px;", "+ --b: 3px;"]
        );
    }
}
