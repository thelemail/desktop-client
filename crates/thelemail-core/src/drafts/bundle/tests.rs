use serde::Deserialize;

use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FixtureSource {
    filename: String,
    content_type: String,
    disposition: String,
    content_id: Option<String>,
    bytes: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Restored {
    filename: String,
    content_type: String,
    disposition: String,
    content_id: Option<String>,
    payload: String,
}

#[derive(Deserialize)]
struct Vectors {
    sources: Vec<FixtureSource>,
    plaintext: String,
    metas: Vec<DraftAttachmentMeta>,
    restored: Vec<Restored>,
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/compose/draft-bundle.json"
    )))
    .expect("draft bundle vectors")
}

fn disposition(s: &str) -> Disposition {
    if s == "inline" {
        Disposition::Inline
    } else {
        Disposition::Attachment
    }
}

fn sources(v: &Vectors) -> Vec<Source> {
    v.sources
        .iter()
        .map(|s| Source {
            filename: s.filename.clone(),
            content_type: s.content_type.clone(),
            disposition: disposition(&s.disposition),
            content_id: s.content_id.clone(),
            bytes: Arc::new(hex::decode(&s.bytes).expect("hex")),
        })
        .collect()
}

#[test]
fn packing_matches_the_web_bundle_byte_for_byte() {
    let v = vectors();
    let packed = pack(&sources(&v)).expect("pack");
    assert_eq!(hex::encode(&packed.plaintext), v.plaintext);
    assert_eq!(packed.metas, v.metas);
}

#[test]
fn a_web_bundle_unpacks_to_the_web_files() {
    let v = vectors();
    let plain = hex::decode(&v.plaintext).expect("hex");
    let files = unpack(&plain, &v.metas).expect("unpack");
    assert_eq!(files.len(), v.restored.len());
    for (file, want) in files.iter().zip(&v.restored) {
        assert_eq!(file.filename, want.filename);
        assert_eq!(file.content_type, want.content_type);
        assert_eq!(file.disposition, disposition(&want.disposition));
        assert_eq!(file.content_id, want.content_id);
        assert_eq!(hex::encode(file.bytes.as_ref()), want.payload);
    }
}

#[test]
fn a_meta_outside_the_bundle_is_refused() {
    let v = vectors();
    let plain = hex::decode(&v.plaintext).expect("hex");
    let mut metas = v.metas.clone();
    metas[0].offset = plain.len() as u64;
    assert!(matches!(unpack(&plain, &metas), Err(DraftError::Bundle)));
    let mut metas = v.metas;
    metas[1].length = u64::MAX;
    assert!(matches!(unpack(&plain, &metas), Err(DraftError::Bundle)));
}

#[test]
fn a_meta_that_cuts_a_frame_short_is_refused() {
    let v = vectors();
    let plain = hex::decode(&v.plaintext).expect("hex");
    let mut metas = v.metas;
    metas[0].length -= 1;
    assert!(matches!(unpack(&plain, &metas), Err(DraftError::Bundle)));
}

#[test]
fn nothing_packs_to_an_empty_bundle() {
    let packed = pack(&[]).expect("pack");
    assert!(packed.plaintext.is_empty());
    assert!(packed.metas.is_empty());
}
