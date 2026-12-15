use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thelemail_embed::recipe::{PassageRef, SourcePart};
use thelemail_embed::{
    AssetId, DOCUMENT_EPOCH, MANIFEST, Model, Runtime, SEMANTIC_EPOCH, epoch_input, to_half,
};

const DIGEST: &str = "14e43e73835d790323bb8221ca622975cef2f261f0bd4a186a54026267446879";
const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/search/search-conformance-v1.json"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestCase {
    hash: String,
    epoch_input: String,
    epoch: i64,
    model_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tolerance {
    dot: f64,
    max_abs: f64,
    norm: f64,
}

#[derive(Deserialize)]
struct Input {
    subject: Option<String>,
    parts: Vec<SourcePart>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedPassage {
    field: u8,
    attachment_id: Option<String>,
    place: Option<String>,
    ids: Vec<u32>,
    refs: Vec<PassageRef>,
    vector: Vec<f32>,
}

#[derive(Deserialize)]
struct Expect {
    ok: bool,
    passages: Option<Vec<ExpectedPassage>>,
}

#[derive(Deserialize)]
struct RecipeCase {
    name: String,
    input: Input,
    expect: Expect,
}

#[derive(Deserialize)]
struct QueryCase {
    text: String,
    ids: Option<Vec<u32>>,
    vector: Option<Vec<f32>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Section {
    manifest: ManifestCase,
    tolerance: Tolerance,
    recipe: Vec<RecipeCase>,
    queries: Vec<QueryCase>,
    half: Vec<(u32, u16)>,
}

#[derive(Deserialize)]
struct ConformanceFile {
    version: u32,
    vectors: Section,
}

static SECTION: LazyLock<Section> = LazyLock::new(|| {
    let raw = std::fs::read(FILE).expect("conformance file");
    assert_eq!(
        hex::encode(Sha256::digest(&raw)),
        DIGEST,
        "conformance file digest"
    );
    let file: ConformanceFile = serde_json::from_slice(&raw).expect("conformance JSON");
    assert_eq!(file.version, 1);
    file.vectors
});

fn model_cache() -> PathBuf {
    std::env::var_os("THELEMAIL_MODEL_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cache/thelemail/models")
        })
}

fn staged_assets() -> Option<PathBuf> {
    let cache = model_cache();
    let dir = std::env::temp_dir().join(format!(
        "thelemail-embed-conformance-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).ok()?;
    for id in [AssetId::Model, AssetId::Tokenizer, AssetId::TokenizerConfig] {
        let asset = MANIFEST.asset(id);
        let from = cache.join(&asset.sha256);
        if !from.exists() {
            return None;
        }
        let to = dir.join(asset.file_name());
        if !to.exists() {
            std::fs::hard_link(&from, &to)
                .or_else(|_| std::fs::copy(&from, &to).map(|_| ()))
                .ok()?;
        }
    }
    Some(dir)
}

fn runtime_library() -> Option<PathBuf> {
    std::env::var_os("ORT_DYLIB_PATH")
        .map(PathBuf::from)
        .filter(|p| Path::new(p).exists())
}

static MODEL: LazyLock<Option<Mutex<Model>>> = LazyLock::new(|| {
    let required = std::env::var("THELEMAIL_EMBED").as_deref() == Ok("require");
    let (Some(dir), Some(library)) = (staged_assets(), runtime_library()) else {
        assert!(
            !required,
            "THELEMAIL_EMBED=require but the model cache or ORT_DYLIB_PATH is missing"
        );
        return None;
    };
    Some(Mutex::new(
        Model::load(
            &Runtime {
                library: Some(library),
                threads: 1,
            },
            &dir,
        )
        .expect("model loads"),
    ))
});

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum()
}

fn close(name: &str, got: &[f32], want: &[f32]) {
    let t = &SECTION.tolerance;
    assert!((dot(got, got).sqrt() - 1.0).abs() < t.norm, "{name}: norm");
    assert!(dot(got, want) > t.dot, "{name}: dot {}", dot(got, want));
    let worst = got
        .iter()
        .zip(want)
        .map(|(a, b)| f64::from((a - b).abs()))
        .fold(0.0, f64::max);
    assert!(worst < t.max_abs, "{name}: max abs {worst}");
}

#[test]
fn manifest_and_epoch_match_the_reference() {
    let m = &SECTION.manifest;
    assert_eq!(MANIFEST.hash, m.hash);
    assert_eq!(MANIFEST.model_id(), m.model_id);
    assert_eq!(epoch_input(&MANIFEST.hash, DOCUMENT_EPOCH), m.epoch_input);
    assert_eq!(*SEMANTIC_EPOCH, m.epoch);
}

#[test]
fn half_precision_matches_bit_for_bit() {
    for (bits, half) in &SECTION.half {
        assert_eq!(to_half(f32::from_bits(*bits)), *half, "{bits:08x}");
    }
}

#[test]
fn recipe_matches_the_reference() {
    let Some(model) = MODEL.as_ref() else { return };
    let model = model.lock().expect("model lock");
    for case in &SECTION.recipe {
        let got = model.passages(case.input.subject.as_deref(), &case.input.parts);
        if !case.expect.ok {
            assert_eq!(got, Err(thelemail_embed::Failure::TooMany), "{}", case.name);
            continue;
        }
        let got = got.unwrap_or_else(|e| panic!("{}: {e}", case.name));
        let want = case.expect.passages.as_ref().expect("passages");
        assert_eq!(got.len(), want.len(), "{}", case.name);
        for (i, (g, w)) in got.iter().zip(want).enumerate() {
            assert_eq!(g.field, w.field, "{} {i}", case.name);
            assert_eq!(g.attachment_id, w.attachment_id, "{} {i}", case.name);
            assert_eq!(g.place, w.place, "{} {i}", case.name);
            assert_eq!(g.ids, w.ids, "{} {i} ids", case.name);
            assert_eq!(g.refs, w.refs, "{} {i} refs", case.name);
        }
    }
}

#[test]
fn vectors_match_the_reference_within_tolerance() {
    let Some(model) = MODEL.as_ref() else { return };
    let mut model = model.lock().expect("model lock");
    for case in &SECTION.recipe {
        for (i, p) in case.expect.passages.iter().flatten().enumerate() {
            let got = model
                .vector(&p.ids)
                .unwrap_or_else(|e| panic!("{} {i}: {e}", case.name));
            close(&format!("{} {i}", case.name), &got, &p.vector);
        }
    }
}

#[test]
fn queries_match_the_reference() {
    let Some(model) = MODEL.as_ref() else { return };
    let mut model = model.lock().expect("model lock");
    for q in &SECTION.queries {
        if q.error.is_some() {
            assert_eq!(
                model.query_input(&q.text),
                Err(thelemail_embed::Failure::TooLong)
            );
            continue;
        }
        assert_eq!(
            model.query_input(&q.text).as_ref().ok(),
            q.ids.as_ref(),
            "{}",
            q.text
        );
        close(
            &q.text,
            &model.query(&q.text).expect("query"),
            q.vector.as_ref().expect("vector"),
        );
    }
}
