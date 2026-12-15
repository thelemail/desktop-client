use std::path::PathBuf;

use thelemail_embed::{AssetId, MANIFEST, load_tokenizer};

fn tokenizer_path() -> Option<PathBuf> {
    let cache = std::env::var_os("THELEMAIL_MODEL_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cache/thelemail/models")
        });
    let path = cache.join(&MANIFEST.asset(AssetId::Tokenizer).sha256);
    let found = path.exists();
    assert!(
        found || std::env::var("THELEMAIL_EMBED").as_deref() != Ok("require"),
        "THELEMAIL_EMBED=require but the tokenizer is not cached"
    );
    found.then_some(path)
}

fn strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(s) => out.push(s.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|v| strings(v, out)),
        serde_json::Value::Object(map) => map.values().for_each(|v| strings(v, out)),
        _ => {}
    }
}

fn generated() -> Vec<String> {
    let pieces = [
        "Hello",
        " world",
        "  ",
        "\t",
        "\n\n",
        "Привет",
        "мир",
        "こんにちは",
        "世界",
        "안녕",
        "مرحبا",
        "שלום",
        "नमस्ते",
        "ไทย",
        "Ελλάδα",
        "😀",
        "👨‍👩‍👧",
        "\u{1F1FA}\u{1F1F8}",
        "café",
        "cafe\u{301}",
        "ﬁ",
        "Ⅻ",
        "①",
        "ｆｕｌｌ",
        "<s>",
        "</s>",
        "<unk>",
        "<mask>",
        "<pad>",
        "x<s>y",
        "http://a.b/c?d=e",
        "a@b.test",
        "3.14159",
        "—",
        "…",
        "\u{200B}",
        "\u{FEFF}",
        "\u{0}",
        "𝔘𝔫𝔦",
        "\u{10FFFF}",
        "ŉ",
        "İstanbul",
        "straße",
        "ǅ",
        "Re: Fwd:",
        "....",
        "!!!",
        "\u{3000}",
        "tab\tsep",
        "\r\n",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    (0..4000)
        .map(|_| {
            let n = 1 + (next() % 12) as usize;
            (0..n)
                .map(|_| pieces[(next() % pieces.len() as u64) as usize])
                .collect::<String>()
        })
        .collect()
}

#[test]
fn compact_unigram_matches_the_reference_tokenizer() {
    let Some(path) = tokenizer_path() else {
        return;
    };
    let reference = tokenizers::Tokenizer::from_file(&path).expect("reference");
    let compact = load_tokenizer(&path).expect("compact");
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../fixtures/search/search-conformance-v1.json"
    ))
    .expect("fixture");
    let mut corpus = Vec::new();
    strings(&fixture, &mut corpus);
    corpus.extend(generated());
    corpus.push(String::new());
    assert!(corpus.len() > 4000);
    for text in &corpus {
        for special in [false, true] {
            let want = reference
                .encode(text.as_str(), special)
                .expect("reference encode");
            let got = compact
                .encode(text.as_str(), special)
                .expect("compact encode");
            assert_eq!(got.get_ids(), want.get_ids(), "{text:?}");
            assert_eq!(got.get_offsets(), want.get_offsets(), "{text:?}");
        }
    }
}
