use base64::Engine as _;
use serde::Deserialize;
use thelemail_search::artifact::{decode, encode};

#[derive(Deserialize)]
struct Document {
    name: String,
    bytes: String,
}

#[derive(Deserialize)]
struct Normalized {
    name: String,
    input: String,
    output: String,
}

#[derive(Deserialize)]
struct Rejected {
    name: String,
    input: String,
    error: String,
}

#[derive(Deserialize)]
struct Fixtures {
    documents: Vec<Document>,
    normalized: Vec<Normalized>,
    rejected: Vec<Rejected>,
}

fn fixtures() -> Fixtures {
    serde_json::from_str(include_str!("../../../fixtures/search/artifacts.json")).unwrap()
}

fn bytes(b64: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap()
}

#[test]
fn web_documents_decode_and_encode_byte_for_byte() {
    let f = fixtures();
    assert!(!f.documents.is_empty());
    for d in f.documents {
        let raw = bytes(&d.bytes);
        let payload = decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", d.name));
        assert_eq!(encode(&payload), raw, "{}", d.name);
    }
}

#[test]
fn lenient_inputs_normalize_like_the_web() {
    for n in fixtures().normalized {
        let payload = decode(&bytes(&n.input)).unwrap_or_else(|e| panic!("{}: {e}", n.name));
        assert_eq!(encode(&payload), bytes(&n.output), "{}", n.name);
    }
}

#[test]
fn malformed_documents_fail_on_the_same_check() {
    for r in fixtures().rejected {
        let err = decode(&bytes(&r.input)).expect_err(&r.name);
        assert_eq!(err.0, r.error, "{}", r.name);
    }
}
