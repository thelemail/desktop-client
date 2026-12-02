mod support;

use std::sync::Arc;
use std::time::Duration;

use thelemail_core::compose::subjects::reply_subject;
use thelemail_core::compose::threading::{ReplyThreadIds, reply_thread_headers};
use thelemail_core::send::{ComposeInput, DispatchOptions, SendingAccount, dispatch_send};
use thelemail_core::{Core, mirror};
use thelemail_mime::Party;

struct Signed {
    core: Arc<Core>,
    account: SendingAccount,
    _dir: tempfile::TempDir,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name}"))
}

fn open(rt: &tokio::runtime::Runtime, email: &str, password: &str) -> Signed {
    let core = Core::new(support::config()).expect("core");
    let session = support::sign_in_as(core.keystore(), rt, email, password);
    core.auth().adopt(
        &session.account_id,
        &session.access_token,
        Duration::from_secs(900),
        None,
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let key = thelemail_store::generate_db_key();
    let conn =
        thelemail_store::open_account_db(&dir.path().join("offline.db"), &key, &session.account_id)
            .expect("open mirror");
    core.mirror()
        .adopt_connection(&session.account_id, conn)
        .expect("adopt mirror");
    Signed {
        core,
        account: SendingAccount {
            account_id: session.account_id,
            email: email.to_owned(),
            full_name: None,
        },
        _dir: dir,
    }
}

struct Arrived {
    id: String,
    mime: String,
}

fn arrived(rt: &tokio::runtime::Runtime, who: &Signed, subject: &str) -> Arrived {
    for _ in 0..30 {
        rt.block_on(mirror::backfill(
            who.core.clone(),
            who.account.account_id.clone(),
        ));
        let found = who
            .core
            .mirror()
            .with_conn(&who.account.account_id, |conn| {
                conn.query_row(
                    "SELECT m.id, b.mime FROM messages m \
                     JOIN bodies b ON b.rowid = m.rowid \
                     WHERE m.subject = ?1 AND m.direction <> 'sent' AND b.mime IS NOT NULL",
                    [subject],
                    |r| {
                        Ok(Arrived {
                            id: r.get(0)?,
                            mime: String::from_utf8_lossy(&r.get::<_, Vec<u8>>(1)?).into_owned(),
                        })
                    },
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e.to_string()),
                })
            })
            .expect("query mirror");
        if let Some(found) = found {
            return found;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    panic!("{subject:?} never reached {}", who.account.email);
}

fn header<'a>(mime: &'a str, name: &str) -> Option<&'a str> {
    let head = mime.split("\r\n\r\n").next()?;
    head.split("\r\n")
        .find_map(|l| l.strip_prefix(&format!("{name}: ")))
}

#[test]
#[ignore = "requires a local backend, two dev accounts and a devroot build with the local directory key"]
fn an_internal_send_and_its_reply_arrive_threaded_and_readable() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let ada = open(
        &rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    let bo = open(
        &rt,
        &env("THELEMAIL_TEST_PEER_EMAIL"),
        &env("THELEMAIL_TEST_PEER_PASSWORD"),
    );

    let subject = format!("Native send {}", uuid::Uuid::new_v4().simple());
    let first = ComposeInput {
        to: vec![Party::new("", &bo.account.email)],
        subject: subject.clone(),
        body: "Hello from the native client.\nSecond line é ünïcode.".into(),
        body_html: Some(
            "<p>Hello from the <b>native</b> client.</p><p>Second line é ünïcode.</p>".into(),
        ),
        from_name: Some("Native Sender".into()),
        ..ComposeInput::default()
    };
    let sent = rt
        .block_on(dispatch_send(
            &ada.core,
            &ada.account,
            &first,
            &DispatchOptions::default(),
        ))
        .expect("ada sends");
    assert!(!sent.message_id.is_empty());

    let got = arrived(&rt, &bo, &subject);
    let mime = &got.mime;
    assert_eq!(
        header(mime, "From"),
        Some(format!("\"Native Sender\" <{}>", ada.account.email).as_str())
    );
    assert!(header(mime, "To").is_some_and(|t| t.ends_with(&format!("<{}>", bo.account.email))));
    assert!(header(mime, "Bcc").is_none());
    assert!(mime.contains("multipart/alternative"));
    let external = header(mime, "Message-ID").expect("message id").to_owned();
    assert!(external.ends_with(&format!(
        "@{}>",
        ada.account.email.split('@').nth(1).unwrap()
    )));

    let threading = reply_thread_headers(&ReplyThreadIds {
        seed_id: got.id.clone(),
        external_message_id: Some(external.clone()),
        references: Vec::new(),
    });
    let reply = ComposeInput {
        to: vec![Party::new("", &ada.account.email)],
        subject: reply_subject(&subject),
        body: "Got it.".into(),
        in_reply_to_message_id: Some(threading.in_reply_to_message_id),
        in_reply_to_header: threading.in_reply_to_header,
        references: threading.references,
        ..ComposeInput::default()
    };
    rt.block_on(dispatch_send(
        &bo.core,
        &bo.account,
        &reply,
        &DispatchOptions::default(),
    ))
    .expect("bo replies");

    let back = arrived(&rt, &ada, &reply_subject(&subject));
    assert_eq!(header(&back.mime, "In-Reply-To"), Some(external.as_str()));
    assert_eq!(header(&back.mime, "References"), Some(external.as_str()));
    assert!(back.mime.contains("Got it."));
}

#[test]
#[ignore = "requires a local backend, two dev accounts and a devroot build with the local directory key"]
fn a_mixed_send_reaches_the_inside_and_hands_the_outside_to_submission() {
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let ada = open(
        &rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    let bo = open(
        &rt,
        &env("THELEMAIL_TEST_PEER_EMAIL"),
        &env("THELEMAIL_TEST_PEER_PASSWORD"),
    );
    let outside = "nobody@calloway.invalid";
    let subject = format!("Native mixed {}", uuid::Uuid::new_v4());
    let input = ComposeInput {
        to: vec![Party::new("Nobody", outside)],
        cc: vec![Party::new("", &bo.account.email)],
        subject: subject.clone(),
        body: "One copy inside, one in the clear outside.".into(),
        ..ComposeInput::default()
    };
    let opts = DispatchOptions {
        approved: Some(std::collections::HashMap::from([
            (
                bo.account.email.to_lowercase(),
                thelemail_core::trust::enc::Approved::Internal,
            ),
            (
                outside.to_owned(),
                thelemail_core::trust::enc::Approved::Cleartext,
            ),
        ])),
        ..DispatchOptions::default()
    };
    let sent = rt
        .block_on(dispatch_send(&ada.core, &ada.account, &input, &opts))
        .expect("ada sends to both sides");
    assert!(!sent.message_id.is_empty());

    let got = arrived(&rt, &bo, &subject);
    assert_eq!(
        header(&got.mime, "To"),
        Some(format!("\"Nobody\" <{outside}>").as_str())
    );
    assert!(
        header(&got.mime, "Cc").is_some_and(|cc| cc.contains(&bo.account.email)),
        "{:?}",
        header(&got.mime, "Cc")
    );
    assert!(got.mime.contains("One copy inside"));

    let downgrade = DispatchOptions {
        approved: Some(std::collections::HashMap::from([(
            outside.to_owned(),
            thelemail_core::trust::enc::Approved::Encrypted,
        )])),
        ..DispatchOptions::default()
    };
    let refused = rt.block_on(dispatch_send(
        &ada.core,
        &ada.account,
        &ComposeInput {
            to: vec![Party::new("", outside)],
            subject: format!("{subject} again"),
            body: "x".into(),
            ..ComposeInput::default()
        },
        &downgrade,
    ));
    assert_eq!(
        refused.map(|_| ()),
        Err(thelemail_core::send::SendError::EncryptionDowngrade {
            address: outside.to_owned()
        })
    );
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u32).wrapping_mul(2_654_435_761).to_be_bytes()[0] ^ seed)
        .collect()
}

#[test]
#[ignore = "requires a local backend, two dev accounts and a devroot build with the local directory key"]
fn large_attachments_and_a_pasted_image_arrive_intact() {
    use sha2::{Digest, Sha256};
    use thelemail_core::attachments;
    use thelemail_core::compose::upload::{
        Outcome, Policy, Source, Uploaded, compose_attachments, upload,
    };
    use thelemail_mime::Disposition;
    use thelemail_render::{BodySource, InlineParts, RenderOptions, render_body_with};
    use tokio_util::sync::CancellationToken;

    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let ada = open(
        &rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    let bo = open(
        &rt,
        &env("THELEMAIL_TEST_PEER_EMAIL"),
        &env("THELEMAIL_TEST_PEER_PASSWORD"),
    );
    let cid = format!("img-{}@thelemail.local", uuid::Uuid::new_v4().simple());
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(64, 48)
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("png");
    let sources = vec![
        Source {
            filename: "survey.bin".into(),
            content_type: "application/octet-stream".into(),
            disposition: Disposition::Attachment,
            content_id: None,
            bytes: std::sync::Arc::new(pattern(24 * 1024 * 1024, 7)),
        },
        Source {
            filename: "notes été.pdf".into(),
            content_type: "application/pdf".into(),
            disposition: Disposition::Attachment,
            content_id: None,
            bytes: std::sync::Arc::new(pattern(3 * 1024 * 1024 + 17, 3)),
        },
        Source {
            filename: "image.png".into(),
            content_type: "image/png".into(),
            disposition: Disposition::Inline,
            content_id: Some(cid.clone()),
            bytes: std::sync::Arc::new(png.into_inner()),
        },
    ];
    let cancel = CancellationToken::new();
    let items: Vec<Uploaded> = sources
        .iter()
        .enumerate()
        .map(|(i, source)| {
            let outcome = rt.block_on(upload(
                &ada.core,
                &ada.account.account_id,
                source,
                std::slice::from_ref(&bo.account.email),
                i as u32,
                Policy::default(),
                &cancel,
                &|_| {},
            ));
            let Outcome::Ready(copies) = outcome else {
                panic!("{} did not upload: {outcome:?}", source.filename)
            };
            Uploaded {
                source: source.clone(),
                copies,
            }
        })
        .collect();

    let subject = format!("Native attachments {}", uuid::Uuid::new_v4().simple());
    let input = ComposeInput {
        to: vec![Party::new("", &bo.account.email)],
        subject: subject.clone(),
        body: "Files attached.".into(),
        body_html: Some(format!(
            "<p>Files attached.</p><p><img data-thelemail-inline-image=\"{cid}\" alt=\"\" src=\"cid:{cid}\"></p>"
        )),
        attachments: compose_attachments(&items),
        ..ComposeInput::default()
    };
    rt.block_on(dispatch_send(
        &ada.core,
        &ada.account,
        &input,
        &DispatchOptions::default(),
    ))
    .expect("ada sends with attachments");

    let got = arrived(&rt, &bo, &subject);
    let listed = rt
        .block_on(attachments::list(
            &bo.core,
            &bo.account.account_id,
            &got.id,
            &[],
            true,
        ))
        .expect("bo lists the attachments");
    assert_eq!(listed.len(), sources.len());
    let mut inline = InlineParts::new();
    for (item, source) in listed.iter().zip(&sources) {
        let frame = rt
            .block_on(attachments::frame(
                &bo.core,
                &bo.account.account_id,
                &got.id,
                item,
            ))
            .expect("bo opens the attachment");
        assert_eq!(frame.header.filename, source.filename);
        assert_eq!(
            Sha256::digest(&frame.payload),
            Sha256::digest(source.bytes.as_slice()),
            "{}",
            source.filename
        );
        if let Some((found, part)) = rt
            .block_on(attachments::inline_image(
                &bo.core,
                &bo.account.account_id,
                &got.id,
                item,
            ))
            .expect("inline image")
        {
            inline.insert(found, part);
        }
    }
    assert_eq!(inline.keys().collect::<Vec<_>>(), [&cid]);
    let rendered = render_body_with(
        BodySource::Mime(got.mime.as_bytes()),
        RenderOptions::default(),
        &inline,
    );
    assert!(
        rendered
            .content_html
            .as_deref()
            .is_some_and(|h| h.contains("data:image/png;base64,")),
        "the pasted image renders inline"
    );
}

#[test]
#[ignore = "requires a local backend, two dev accounts and a devroot build with the local directory key"]
fn a_draft_saves_reopens_and_deletes() {
    use thelemail_core::compose::upload::Source;
    use thelemail_core::drafts::bundle::restore;
    use thelemail_core::drafts::doc::{
        Bundle, DRAFT_DOC_VERSION, DraftDoc, DraftFrom, DraftRecipient, delete, new_draft_id,
        open as reopen, save,
    };
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    let ada = open(
        &rt,
        &env("THELEMAIL_TEST_EMAIL"),
        &env("THELEMAIL_TEST_PASSWORD"),
    );
    let id = new_draft_id();
    let doc = DraftDoc {
        v: DRAFT_DOC_VERSION,
        from: DraftFrom {
            email: ada.account.email.clone(),
            name: String::new(),
        },
        to: vec![DraftRecipient {
            name: None,
            address: env("THELEMAIL_TEST_PEER_EMAIL"),
        }],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: format!("Native draft {}", uuid::Uuid::new_v4().simple()),
        body_html: "<p>Draft é ünïcode</p>".into(),
        body_text: "Draft é ünïcode".into(),
        in_reply_to_message_id: None,
        in_reply_to_header: None,
        references: None,
        reply: None,
        attachments: Vec::new(),
    };
    let files = vec![
        Source {
            filename: "notes.txt".into(),
            content_type: "text/plain".into(),
            disposition: thelemail_mime::Disposition::Attachment,
            content_id: None,
            bytes: std::sync::Arc::new(b"draft notes".to_vec()),
        },
        Source {
            filename: "dot.png".into(),
            content_type: "image/png".into(),
            disposition: thelemail_mime::Disposition::Inline,
            content_id: Some("dot@thelemail".into()),
            bytes: std::sync::Arc::new(vec![137, 80, 78, 71]),
        },
    ];
    let saved = rt
        .block_on(save(
            &ada.core,
            &ada.account.account_id,
            &id,
            &doc,
            &Bundle::Replace(files.clone()),
        ))
        .expect("draft saves");
    assert_eq!(saved.metas.len(), 2);
    let back = rt
        .block_on(reopen(&ada.core, &ada.account.account_id, &id))
        .expect("draft reopens");
    assert_eq!(back.doc.subject, doc.subject);
    assert_eq!(back.doc.attachments, saved.metas);
    let pointer = back.bundle.expect("bundle pointer");
    let restored = rt
        .block_on(restore(
            &ada.core,
            &ada.account.account_id,
            &pointer,
            &back.doc.attachments,
        ))
        .expect("bundle restores");
    assert_eq!(restored, files);
    rt.block_on(save(
        &ada.core,
        &ada.account.account_id,
        &id,
        &doc,
        &Bundle::Clear,
    ))
    .expect("draft clears its bundle");
    let cleared = rt
        .block_on(reopen(&ada.core, &ada.account.account_id, &id))
        .expect("draft reopens");
    assert_eq!(cleared.doc, doc);
    assert!(cleared.bundle.is_none());
    rt.block_on(delete(&ada.core, &ada.account.account_id, &id))
        .expect("draft deletes");
}
