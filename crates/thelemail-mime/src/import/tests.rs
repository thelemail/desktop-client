use super::*;

const RELATED: &str = "From: \"Ada Calloway\" <ada@calloway.test>\r\n\
To: Team: bea@calloway.test, \"Cy\" <cy@calloway.test>;, dot@thelemail.test\r\n\
Cc: eve@calloway.test\r\n\
Subject: =?UTF-8?B?UXVhcnRhbHNiZXJpY2h0IMOcYmVyc2ljaHQ=?=\r\n\
Date: Tue, 03 Nov 2026 09:30:00 +0100\r\n\
Message-ID: <q3@calloway.test>\r\n\
In-Reply-To: <q2@calloway.test>\r\n\
References: <q1@calloway.test>\r\n <q2@calloway.test>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=outer\r\n\
\r\n\
--outer\r\n\
Content-Type: multipart/related; boundary=rel\r\n\
\r\n\
--rel\r\n\
Content-Type: multipart/alternative; boundary=alt\r\n\
\r\n\
--alt\r\n\
Content-Type: text/plain; charset=iso-8859-1\r\n\
Content-Transfer-Encoding: quoted-printable\r\n\
\r\n\
Gr=FC=DFe aus Lissabon\r\n\
--alt\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Hi <img src=\"cid:logo@calloway.test\"> <IMG alt=x SRC='https://cdn.calloway.test/a.png'> <img src=\"https://cdn.calloway.test/a.png\"></p>\r\n\
--alt--\r\n\
--rel\r\n\
Content-Type: image/png\r\n\
Content-ID: <logo@calloway.test>\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
iVBORw0KGgo=\r\n\
--rel--\r\n\
--outer\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQ=\r\n\
--outer\r\n\
Content-Type: application/octet-stream\r\n\
Content-Disposition: attachment\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
AQID\r\n\
--outer\r\n\
Content-Type: text/csv\r\n\
Content-Disposition: attachment; filename=\"empty.csv\"\r\n\
\r\n\
\r\n\
--outer--\r\n";

fn party(display: &str, address: &str) -> Party {
    Party {
        display: display.into(),
        address: address.into(),
    }
}

#[test]
fn a_related_multipart_message_keeps_every_field_the_import_needs() {
    let eml = parse_import(RELATED.as_bytes()).expect("parsed");
    assert_eq!(eml.message_id.as_deref(), Some("<q3@calloway.test>"));
    assert_eq!(eml.in_reply_to.as_deref(), Some("<q2@calloway.test>"));
    assert_eq!(
        eml.references,
        vec!["<q1@calloway.test>", "<q2@calloway.test>"]
    );
    assert_eq!(eml.date_ms, Some(1_793_694_600_000));
    assert_eq!(eml.subject, "Quartalsbericht Übersicht");
    assert_eq!(eml.from, party("Ada Calloway", "ada@calloway.test"));
    assert_eq!(
        eml.to,
        vec![
            party("", "bea@calloway.test"),
            party("Cy", "cy@calloway.test"),
            party("", "dot@thelemail.test"),
        ]
    );
    assert_eq!(eml.cc, vec![party("", "eve@calloway.test")]);
    assert_eq!(
        eml.text.as_deref().map(str::trim),
        Some("Grüße aus Lissabon")
    );
    assert!(
        eml.html
            .as_deref()
            .is_some_and(|h| h.contains("cid:logo@calloway.test"))
    );

    assert_eq!(eml.attachments.len(), 3);
    let logo = &eml.attachments[0];
    assert_eq!(logo.filename, "logo@calloway.test");
    assert_eq!(logo.mime_type, "image/png");
    assert_eq!(logo.content_id.as_deref(), Some("logo@calloway.test"));
    assert!(logo.goes_in_body());
    let report = &eml.attachments[1];
    assert_eq!(report.filename, "report.pdf");
    assert_eq!(report.disposition, ImportDisposition::Attachment);
    assert_eq!(report.bytes, b"%PDF-1.4");
    let unnamed = &eml.attachments[2];
    assert_eq!(unnamed.filename, "attachment-2");
    assert_eq!(unnamed.bytes, [1, 2, 3]);
}

#[test]
fn remote_images_are_found_once_each_and_cid_sources_are_ignored() {
    let eml = parse_import(RELATED.as_bytes()).expect("parsed");
    assert_eq!(
        remote_image_urls(eml.html.as_deref().unwrap_or_default()),
        vec!["https://cdn.calloway.test/a.png"]
    );
    assert_eq!(
        remote_image_urls("<imgx src=\"https://a.test/x\"><img data-src=\"https://b.test/y\">"),
        Vec::<String>::new()
    );
}

#[test]
fn a_bare_message_falls_back_to_empty_values() {
    let eml = parse_import(b"Subject: hi\r\n\r\nbody\r\n").expect("parsed");
    assert_eq!(eml.from, Party::default());
    assert_eq!(eml.message_id, None);
    assert!(eml.references.is_empty());
    assert_eq!(eml.date_ms, None);
    assert_eq!(eml.html, None);
    assert_eq!(eml.text.as_deref().map(str::trim), Some("body"));
}

#[test]
fn remote_sources_are_rewritten_in_place_and_the_rest_is_untouched() {
    let html = "<p>a</p><img alt=\"x\" src=\"https://a.test/1.png\"><IMG SRC=https://b.test/2.png><img src='cid:k'>";
    let out = replace_image_sources(html, |url| {
        (url == "https://a.test/1.png").then(|| "cid:ri-0@thelemail.import".to_owned())
    });
    assert_eq!(
        out,
        "<p>a</p><img alt=\"x\" src=\"cid:ri-0@thelemail.import\"><IMG SRC=https://b.test/2.png><img src='cid:k'>"
    );
}
