use serde::Deserialize;
use sha2::{Digest, Sha256};
use thelemail_search::vectors::{
    LocalPart, PortablePassage, PortableRef, VectorsPayload, decode, encode, parts_digest, to_local,
};

const DIGEST: &str = "14e43e73835d790323bb8221ca622975cef2f261f0bd4a186a54026267446879";
const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/search/search-conformance-v1.json"
);

#[derive(Deserialize)]
struct DigestCase {
    parts: Vec<(i64, String)>,
    h: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRef {
    part: i64,
    start: i64,
    end: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePassage {
    field: i64,
    attachment_id: Option<String>,
    place: Option<String>,
    refs: Vec<WireRef>,
    vector: String,
}

#[derive(Deserialize)]
struct WirePayload {
    epoch: i64,
    parts: i64,
    digest: String,
    passages: Vec<WirePassage>,
}

#[derive(Deserialize)]
struct CodecCase {
    name: String,
    payload: WirePayload,
    bytes: String,
}

#[derive(Deserialize)]
struct RejectedCase {
    name: String,
    bytes: String,
    error: String,
}

#[derive(Deserialize)]
struct LocalCasePart {
    field: i64,
    text: String,
}

#[derive(Deserialize)]
struct LocalCase {
    name: String,
    bytes: String,
    parts: Vec<LocalCasePart>,
    ok: bool,
}

#[derive(Deserialize)]
struct Section {
    digests: Vec<DigestCase>,
    codec: Vec<CodecCase>,
    rejected: Vec<RejectedCase>,
    local: Vec<LocalCase>,
}

#[derive(Deserialize)]
struct File {
    vectors: Section,
}

fn section() -> Section {
    let raw = std::fs::read(FILE).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&raw)), DIGEST);
    serde_json::from_slice::<File>(&raw).unwrap().vectors
}

fn payload(w: WirePayload) -> VectorsPayload {
    VectorsPayload {
        epoch: w.epoch,
        parts: w.parts,
        digest: w.digest,
        passages: w
            .passages
            .into_iter()
            .map(|p| PortablePassage {
                field: p.field,
                attachment_id: p.attachment_id,
                place: p.place,
                refs: p
                    .refs
                    .into_iter()
                    .map(|r| PortableRef {
                        part: r.part,
                        start: r.start,
                        end: r.end,
                    })
                    .collect(),
                vector: hex::decode(p.vector).unwrap(),
            })
            .collect(),
    }
}

#[test]
fn part_digests_match_the_web() {
    for case in section().digests {
        let got = parts_digest(case.parts.iter().map(|(f, t)| (*f, t.as_str())));
        assert_eq!(got, case.h);
    }
}

#[test]
fn payloads_encode_and_decode_byte_for_byte() {
    for case in section().codec {
        let expected = payload(case.payload);
        let bytes = hex::decode(&case.bytes).unwrap();
        assert_eq!(hex::encode(encode(&expected)), case.bytes, "{}", case.name);
        assert_eq!(decode(&bytes).unwrap(), expected, "{}", case.name);
    }
}

#[test]
fn malformed_payloads_are_refused_with_the_web_reason() {
    for case in section().rejected {
        let bytes = hex::decode(&case.bytes).unwrap();
        let err = decode(&bytes).expect_err(&case.name);
        assert_eq!(err.0, case.error, "{}", case.name);
    }
}

#[test]
fn local_refs_are_checked_in_utf16_units() {
    for case in section().local {
        let parts: Vec<LocalPart> = case
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| LocalPart {
                id: 100 + i as i64,
                field: p.field,
                text: p.text.clone(),
            })
            .collect();
        let decoded = decode(&hex::decode(&case.bytes).unwrap()).unwrap();
        let local = to_local(&decoded, &parts);
        assert_eq!(local.is_some(), case.ok, "{}", case.name);
        if let Some(local) = local {
            for (p, l) in decoded.passages.iter().zip(&local) {
                for (r, lr) in p.refs.iter().zip(&l.refs) {
                    assert_eq!(lr.part, 100 + r.part);
                    assert_eq!((lr.start, lr.end), (r.start, r.end));
                }
            }
        }
    }
}
