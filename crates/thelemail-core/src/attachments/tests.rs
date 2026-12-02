use sha2::{Digest, Sha256};
use thelemail_keystore::attframe::{self, AttHeader};

use super::*;

fn framed(payload: &[u8], disposition: &str, sha: Option<String>) -> Vec<u8> {
    attframe::build(
        &AttHeader {
            v: 1,
            filename: "plan.png".into(),
            content_type: "image/png".into(),
            disposition: disposition.into(),
            content_id: None,
            plaintext_size: 0,
            plaintext_sha256: sha,
        },
        payload,
    )
    .expect("frame")
}

fn sha(payload: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(payload))
}

#[test]
fn a_frame_opens_when_its_digest_matches() {
    let frame = open_frame(&framed(b"pixels", "attachment", Some(sha(b"pixels")))).expect("open");
    assert_eq!(frame.payload, b"pixels");
    assert_eq!(frame.header.filename, "plan.png");
    assert_eq!(frame.header.size, 6);
}

#[test]
fn a_frame_with_a_wrong_digest_is_damaged() {
    assert_eq!(
        open_frame(&framed(b"pixels", "attachment", Some(sha(b"other")))),
        Err(AttError::Damaged)
    );
    assert_eq!(
        open_frame(&framed(b"pixels", "attachment", Some("not base64!".into()))),
        Err(AttError::Damaged)
    );
    assert_eq!(open_frame(b"TMA1junk"), Err(AttError::Damaged));
}

fn item(is_inline: bool, disposition: Option<&str>) -> Item {
    Item {
        id: "a".into(),
        ordinal: 0,
        pointer: BlobPointer {
            path: "/v1/attachments/a".into(),
            size_bytes: 900,
            ..BlobPointer::default()
        },
        is_inline,
        header: disposition.map(|d| Header {
            filename: "a.png".into(),
            content_type: "image/png".into(),
            disposition: d.into(),
            content_id: None,
            size: 12,
        }),
    }
}

#[test]
fn inline_parts_are_hidden_by_the_server_flag_or_the_frame() {
    assert!(item(false, None).listed());
    assert!(item(false, Some("attachment")).listed());
    assert!(!item(true, None).listed());
    assert!(!item(false, Some("Inline")).listed());
}

#[test]
fn the_size_comes_from_the_header_once_known() {
    assert_eq!(item(false, None).size(), 900);
    assert_eq!(item(false, Some("attachment")).size(), 12);
}

fn sized(n: usize) -> Arc<Frame> {
    Arc::new(Frame {
        header: item(false, Some("attachment")).header.unwrap(),
        payload: vec![0; n],
    })
}

#[test]
fn memory_keeps_three_recent_frames_within_the_byte_budget() {
    let cache = Attachments::default();
    for id in ["a", "b", "c", "d"] {
        cache.remember(key("acct", id), sized(10));
    }
    assert!(cache.remembered("acct:a").is_none());
    assert!(cache.remembered("acct:b").is_some());

    cache.remember(key("acct", "big"), sized(MEMORY_BYTES - 5));
    assert!(cache.remembered("acct:big").is_some());
    assert!(cache.remembered("acct:d").is_none());

    cache.remember(key("acct", "huge"), sized(MEMORY_BYTES + 1));
    assert!(cache.remembered("acct:huge").is_none());
}

#[test]
fn forgetting_an_account_drops_only_its_frames() {
    let cache = Attachments::default();
    cache.remember(key("one", "a"), sized(1));
    cache.remember(key("two", "a"), sized(1));
    cache.forget("one");
    assert!(cache.remembered("one:a").is_none());
    assert!(cache.remembered("two:a").is_some());
    cache.forget_all();
    assert!(cache.remembered("two:a").is_none());
}

#[test]
fn text_drops_a_bom_and_replaces_invalid_bytes() {
    assert_eq!(text(b"\xEF\xBB\xBFhi"), "hi");
    assert_eq!(text(b"a\xFFb"), "a\u{FFFD}b");
}

#[test]
fn only_inline_images_with_a_content_id_feed_the_body() {
    let header = |disposition: &str, content_type: &str, cid: Option<&str>| Header {
        filename: "a.png".into(),
        content_type: content_type.into(),
        disposition: disposition.into(),
        content_id: cid.map(str::to_owned),
        size: 1,
    };
    assert_eq!(
        inline_cid(&header(
            "inline",
            "image/png",
            Some("<img-1@thelemail.local>")
        )),
        Some("img-1@thelemail.local".into())
    );
    assert_eq!(
        inline_cid(&header("Inline", "IMAGE/JPEG", Some("x"))),
        Some("x".into())
    );
    assert_eq!(
        inline_cid(&header("attachment", "image/png", Some("x"))),
        None
    );
    assert_eq!(
        inline_cid(&header("inline", "application/pdf", Some("x"))),
        None
    );
    assert_eq!(inline_cid(&header("inline", "image/png", None)), None);
    assert_eq!(
        inline_cid(&header("inline", "image/png", Some(" <> "))),
        None
    );
}
