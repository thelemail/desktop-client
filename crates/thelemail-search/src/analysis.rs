use std::collections::HashSet;
use std::sync::LazyLock;

use fancy_regex::Regex;

use crate::text::{normalize, trim, utf16_len};

pub const ANALYZER_VERSION: i64 = 2;
pub const MAX_LITERAL: usize = 4096;

const SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
const SCRIPT_CHAR: &str = r"[[\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{scx=Hangul}\p{scx=Thai}\p{scx=Lao}\p{scx=Khmer}\p{scx=Myanmar}\p{scx=Tibetan}]&&\P{P}]";

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| compile(r"[\p{L}\p{N}._%+'=-]+@(?:[\p{L}\p{N}-]+\.)+[\p{L}\p{N}-]{2,}"));
static URL: LazyLock<Regex> = LazyLock::new(|| {
    compile(&format!(
        r#"(?i)(?<![A-Za-z0-9_])https?://[^{SPACE}<>"'`]+[^{SPACE}<>"'`.,;:!?)\]}}]"#
    ))
});
static DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?<![\p{L}\p{N}@.-])(?:[\p{L}\p{N}](?:[\p{L}\p{N}-]*[\p{L}\p{N}])?\.)+\p{L}[\p{L}\p{N}-]*[\p{L}\p{N}](?![\p{L}\p{N}-])",
    )
});
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?i)(?<![A-Za-z0-9_])[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}(?![A-Za-z0-9_])",
    )
});
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?<![\p{L}\p{N}])[\p{L}\p{N}]*\p{N}[\p{L}\p{N}]*(?:[-/_.#:][\p{L}\p{N}]+)+|(?<![\p{L}\p{N}])[\p{L}\p{N}]+(?:[-/_.#:][\p{L}\p{N}]+)*[-/_.#:][\p{L}\p{N}]*\p{N}[\p{L}\p{N}]*",
    )
});
static UNSEGMENTED: LazyLock<Regex> = LazyLock::new(|| compile(&format!("{SCRIPT_CHAR}+")));
static HAS_UNSEGMENTED: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(SCRIPT_CHAR).unwrap());

pub fn has_unsegmented(text: &str) -> bool {
    HAS_UNSEGMENTED.is_match(text)
}

fn matches<'a>(re: &Regex, text: &'a str) -> impl Iterator<Item = &'a str> {
    re.find_iter(text)
        .filter_map(Result::ok)
        .map(|m| m.as_str())
}

pub fn ascii_domain(domain: &str) -> Option<String> {
    let parsed = url::Url::parse(&format!("http://{domain}")).ok()?;
    let host = parsed.host_str()?;
    (host != domain.to_lowercase()).then(|| host.to_owned())
}

pub fn list_key(value: &str) -> String {
    normalize(crate::text::strip_angles(trim(value))).to_lowercase()
}

pub fn domain_of(address: &str) -> String {
    address
        .rfind('@')
        .map(|at| address[at + 1..].to_lowercase())
        .unwrap_or_default()
}

fn windows(text: &str) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= MAX_LITERAL {
        return vec![text.to_owned()];
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start < units.len() {
        let end = (start + MAX_LITERAL).min(units.len());
        out.push(String::from_utf16_lossy(&units[start..end]));
        if start + MAX_LITERAL >= units.len() {
            break;
        }
        start += MAX_LITERAL - 2;
    }
    out
}

#[derive(Default)]
struct Ordered {
    seen: HashSet<String>,
    out: Vec<String>,
}

impl Ordered {
    fn insert(&mut self, value: String) {
        if self.seen.insert(value.clone()) {
            self.out.push(value);
        }
    }

    fn add(&mut self, value: &str) {
        if utf16_len(value) < 3 && !has_unsegmented(value) {
            return;
        }
        for w in windows(value) {
            self.insert(w);
        }
    }
}

pub fn literals(text: &str) -> Vec<String> {
    let source = normalize(text);
    let mut found = Ordered::default();
    for re in [&*EMAIL, &*URL, &*UUID, &*REFERENCE, &*UNSEGMENTED] {
        for m in matches(re, &source) {
            found.add(m);
        }
    }
    for m in matches(&DOMAIN, &source) {
        found.add(m);
        if let Some(ascii) = ascii_domain(m) {
            found.add(&ascii);
        }
    }
    for m in matches(&EMAIL, &source) {
        let at = m.rfind('@').unwrap();
        let domain = &m[at + 1..];
        found.add(domain);
        if let Some(ascii) = ascii_domain(domain) {
            found.add(&ascii);
            found.add(&format!("{}{ascii}", &m[..=at]));
        }
    }
    found.out
}

pub fn filename_literals(filename: &str) -> Vec<String> {
    let name = normalize(filename).into_owned();
    let mut out = Ordered::default();
    out.insert(name.clone());
    if let Some(dot) = name.rfind('.')
        && dot > 0
        && dot < name.len() - 1
    {
        out.insert(name[dot..].to_owned());
    }
    for l in literals(&name) {
        out.insert(l);
    }
    out.out.into_iter().filter(|v| !v.is_empty()).collect()
}
