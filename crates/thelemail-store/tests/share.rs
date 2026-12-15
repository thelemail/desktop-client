use rusqlite::{Connection, params};
use thelemail_search::artifact::{self, decode, encode};
use thelemail_search::share::{self, Held, Listed, claim, state};
use thelemail_search::types::{coverage, dimension};
use thelemail_store::share::{Settlement, settlement};
use thelemail_store::{index, search_db};

const ACCOUNT: &str = "11111111-2222-3333-4444-555555555555";
const GENERATION: &str = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
const MIME: &str = "From: Mara Calloway <mara@thelemail.test>\r\n\
To: Ivo Calloway <ivo@thelemail.test>\r\n\
Subject: Harbour survey\r\n\
Message-ID: <survey-1@thelemail.test>\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/plain\r\n\
\r\n\
The lock gates open at dawn.\r\n\
--b\r\n\
Content-Type: text/plain; name=\"tides.txt\"\r\n\
Content-Disposition: attachment; filename=\"tides.txt\"\r\n\
\r\n\
High tide at six\r\n\
--b--\r\n";

fn setup() -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let conn = thelemail_store::db::open_account_db(
        &dir.path().join("offline.db"),
        &thelemail_store::db::generate_db_key(),
        ACCOUNT,
    )
    .unwrap();
    let path = search_db::search_db_path(dir.path(), ACCOUNT, GENERATION).unwrap();
    search_db::attach(&conn, &path, &[3; 32]).unwrap();
    (dir, conn)
}

fn message(conn: &Connection, id: &str, at: &str) {
    conn.execute(
        "INSERT INTO messages (id, direction, mailbox_state, stored_at, subject, sender_display, \
         sender_address, snippet, synced_at, preview_state) VALUES (?1,'received','inbox',?2,'Harbour survey','Mara Calloway','mara@thelemail.test','','t','ok')",
        params![id, at],
    )
    .unwrap();
}

fn body(conn: &Connection, id: &str, mime: &str) {
    conn.execute(
        "INSERT INTO bodies (rowid, mime, plain_text, size_bytes, last_access) \
         SELECT rowid, ?2, '', ?3, 't' FROM messages WHERE id = ?1",
        params![id, mime.as_bytes(), mime.len() as i64],
    )
    .unwrap();
}

fn hits(conn: &Connection, word: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM search_parts_fts WHERE search_parts_fts MATCH ?1",
        [word],
        |r| r.get(0),
    )
    .unwrap()
}

fn body_state(conn: &Connection, id: &str) -> Option<i64> {
    conn.query_row(
        "SELECT c.state FROM search_sources s JOIN search_coverage c ON c.source = s.id AND c.dimension = ?2
         WHERE s.source_id = ?1",
        params![id, dimension::BODY],
        |r| r.get(0),
    )
    .ok()
}

fn listed(id: &str, rev: i64, seq: i64) -> Listed {
    Listed {
        source_id: id.to_owned(),
        content_rev: rev,
        component_epoch: artifact::DOCUMENT_EPOCH,
        extraction_rev: 1,
        seq,
        length: 4096,
    }
}

#[test]
fn a_local_document_reads_back_into_a_hydrated_twin() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z");
    body(&conn, "m1", MIME);
    index::refresh(&conn, "m1").unwrap();
    conn.execute(
        "UPDATE search_attachment_queue SET state = ?1, epoch = 1 WHERE source_id = 'm1'",
        [coverage::UNSUPPORTED],
    )
    .unwrap();
    conn.execute(
        "UPDATE search_attachment_queue SET ocr_state = ?1, ocr_epoch = 1, ocr_pack = 'tessdata_fast-65727574',
           ocr_confidence = 54, ocr_low = 1, ocr_from = 1, ocr_to = 50 WHERE source_id = 'm1'",
        [coverage::PARTIAL],
    )
    .unwrap();
    let local = artifact::read(&conn, "m1").unwrap().unwrap();
    assert_eq!(local.body, coverage::COMPLETE);
    assert_eq!(local.subject.as_deref(), Some("Harbour survey"));
    assert_eq!(local.attachment_states.len(), 1);
    assert_eq!(local.ocr_states.len(), 1);
    assert!(local.ocr_states[0].low);
    let wire = encode(&local);
    let decoded = decode(&wire).unwrap();
    assert_eq!(decoded, local);

    message(&conn, "m2", "2026-08-31T11:00:00Z");
    index::refresh(&conn, "m2").unwrap();
    share::list(&conn, &[listed("m2", 7, 1)]).unwrap();
    assert!(index::hydrate(&conn, "m2", &decoded).unwrap());
    share::hydrated(&conn, "m2", 7, 1).unwrap();
    let twin = artifact::read(&conn, "m2").unwrap().unwrap();
    assert_eq!(encode(&twin), wire);
    assert_eq!(hits(&conn, "dawn"), 2);
    let ocr: i64 = conn
        .query_row(
            "SELECT c.state FROM search_sources s JOIN search_coverage c ON c.source = s.id AND c.dimension = ?1
             WHERE s.source_id = 'm2'",
            [dimension::OCR],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ocr, coverage::PARTIAL);
    let scan =
        thelemail_search::attachments::ocr_scan(&conn, "m2", &decoded.ocr_states[0].attachment_id)
            .unwrap()
            .expect("hydrated scan");
    assert_eq!(scan.state, coverage::PARTIAL);
}

#[test]
fn a_hydrated_source_is_never_extracted_from_its_body() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z");
    index::refresh(&conn, "m1").unwrap();
    assert_eq!(body_state(&conn, "m1"), Some(coverage::PENDING));
    let mut payload = decode(&encode(&artifact::DocumentPayload {
        extractor_epoch: artifact::EXTRACTOR_EPOCH,
        size: 10,
        size_version: 1,
        warnings: 0,
        message_id: None,
        list_id: None,
        subject: Some("Harbour survey".to_owned()),
        participants: Vec::new(),
        attachments: Vec::new(),
        parts: Vec::new(),
        attachment_states: Vec::new(),
        ocr_states: Vec::new(),
        body: coverage::COMPLETE,
        attachment_metadata: None,
    }))
    .unwrap();
    payload.parts.push(thelemail_search::types::Part {
        field: thelemail_search::types::field::BODY,
        text: "shared sextant".to_owned(),
        attachment_id: None,
        locator: Some(0),
        place: None,
    });
    share::list(&conn, &[listed("m1", 3, 1)]).unwrap();
    assert!(index::hydrate(&conn, "m1", &payload).unwrap());
    share::hydrated(&conn, "m1", 3, 1).unwrap();
    body(&conn, "m1", MIME);
    conn.execute("UPDATE messages SET read = 1 WHERE id = 'm1'", [])
        .unwrap();
    index::refresh(&conn, "m1").unwrap();
    assert_eq!(hits(&conn, "sextant"), 1);
    assert_eq!(hits(&conn, "dawn"), 0);
    let queued: i64 = conn
        .query_row("SELECT count(*) FROM search_attachment_queue", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(queued, 0);
    let flags: i64 = conn
        .query_row(
            "SELECT flags FROM search_sources WHERE source_id = 'm1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(flags & thelemail_search::types::flag::READ, 0);
}

#[test]
fn hydration_goes_newest_first_within_the_byte_budget() {
    let (_dir, conn) = setup();
    for (id, at) in [
        ("old", "2026-01-01T00:00:00Z"),
        ("new", "2026-06-01T00:00:00Z"),
        ("mid", "2026-03-01T00:00:00Z"),
    ] {
        message(&conn, id, at);
    }
    share::list(
        &conn,
        &[
            listed("old", 1, 1),
            listed("new", 1, 2),
            listed("mid", 1, 3),
            listed("gone", 1, 4),
        ],
    )
    .unwrap();
    let rows = thelemail_store::share::to_hydrate(&conn, 10, 8192).unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.source_id.as_str()).collect();
    assert_eq!(ids, ["new", "mid"]);
    assert_eq!(thelemail_store::share::unhydrated(&conn).unwrap(), 3);
}

#[test]
fn a_newer_listing_replaces_an_older_one_but_never_the_reverse() {
    let (_dir, conn) = setup();
    share::list(&conn, &[listed("m1", 2, 5)]).unwrap();
    share::hydrated(&conn, "m1", 2, 1).unwrap();
    share::list(&conn, &[listed("m1", 2, 5)]).unwrap();
    assert_eq!(
        share::get(&conn, "m1").unwrap().unwrap().state,
        state::HYDRATED
    );
    share::list(&conn, &[listed("m1", 1, 9)]).unwrap();
    assert_eq!(share::get(&conn, "m1").unwrap().unwrap().content_rev, 2);
    let mut other = listed("m1", 2, 9);
    other.component_epoch = 2002;
    share::list(&conn, &[other]).unwrap();
    assert_eq!(
        share::get(&conn, "m1").unwrap().unwrap().state,
        state::REJECTED
    );
    share::list(&conn, &[listed("m1", 3, 10)]).unwrap();
    assert_eq!(
        share::get(&conn, "m1").unwrap().unwrap().state,
        state::LISTED
    );
}

#[test]
fn a_claim_settles_from_what_the_index_knows() {
    let (_dir, conn) = setup();
    let held = |id: &str| Held {
        kind: claim::DOCUMENT,
        source_id: id.to_owned(),
        content_rev: 4,
        claim_id: "c".to_owned(),
        expires_at: 0,
    };
    assert_eq!(
        settlement(&conn, &held("missing")).unwrap(),
        Settlement::Released
    );
    message(&conn, "pending", "2026-08-31T10:00:00Z");
    index::refresh(&conn, "pending").unwrap();
    assert_eq!(
        settlement(&conn, &held("pending")).unwrap(),
        Settlement::NeedsBody
    );
    message(&conn, "ready", "2026-08-31T10:00:00Z");
    body(&conn, "ready", MIME);
    index::refresh(&conn, "ready").unwrap();
    assert_eq!(
        settlement(&conn, &held("ready")).unwrap(),
        Settlement::Uploading
    );
    let due = share::due(&conn, 0, 10).unwrap();
    assert_eq!(
        (due[0].source_id.as_str(), due[0].content_rev),
        ("ready", 4)
    );
    share::uploaded(&conn, "ready", 4, 1, Some(3)).unwrap();
    assert_eq!(settlement(&conn, &held("ready")).unwrap(), Settlement::Done);
    message(&conn, "broken", "2026-08-31T10:00:00Z");
    body(&conn, "broken", "not mime at all");
    for _ in 0..3 {
        thelemail_store::body_failures::strike(&conn, "broken", "decrypt").unwrap();
    }
    conn.execute(
        "UPDATE search_coverage SET state = ?1 WHERE dimension = 2 AND source = (SELECT id FROM search_sources WHERE source_id = 'broken')",
        [coverage::FAILED],
    )
    .unwrap();
    assert_eq!(
        settlement(&conn, &held("broken")).unwrap(),
        Settlement::Failed("decrypt".to_owned())
    );
}

#[test]
fn a_failure_reported_elsewhere_marks_only_unextracted_sources() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z");
    index::refresh(&conn, "m1").unwrap();
    message(&conn, "m2", "2026-08-31T10:00:00Z");
    body(&conn, "m2", MIME);
    index::refresh(&conn, "m2").unwrap();
    assert!(thelemail_store::share::fail(&conn, "m1", 2, "malformed").unwrap());
    assert!(!thelemail_store::share::fail(&conn, "m2", 2, "malformed").unwrap());
    assert_eq!(body_state(&conn, "m1"), Some(coverage::FAILED));
    let a = share::get(&conn, "m1").unwrap().unwrap();
    assert_eq!(
        (a.state, a.reason.as_deref()),
        (state::FAILED, Some("malformed"))
    );
    assert_eq!(
        thelemail_store::share::candidates(&conn, 10).unwrap(),
        vec!["m2".to_owned()]
    );
}

#[test]
fn deleting_a_message_drops_its_artifact_row() {
    let (_dir, conn) = setup();
    message(&conn, "m1", "2026-08-31T10:00:00Z");
    share::list(&conn, &[listed("m1", 1, 1)]).unwrap();
    conn.execute("DELETE FROM messages WHERE id = 'm1'", [])
        .unwrap();
    assert!(share::get(&conn, "m1").unwrap().is_none());
}
