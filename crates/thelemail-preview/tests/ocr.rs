use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use thelemail_preview_proto::{OCR_LANGS, OcrPage, Reply, Request, read_reply, write_frame};

const WAIT: Duration = Duration::from_secs(120);

fn bin_dir() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_thelemail-preview"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/search/ocr")
}

fn shim() -> PathBuf {
    bin_dir().join(if cfg!(windows) {
        "thelemail_ocr.dll"
    } else {
        "libthelemail_ocr.dylib"
    })
}

fn available() -> bool {
    let missing = [shim()]
        .into_iter()
        .chain(
            OCR_LANGS
                .iter()
                .map(|l| bin_dir().join("tessdata").join(format!("{l}.traineddata"))),
        )
        .find(|p| !p.is_file());
    match missing {
        None => true,
        Some(path) => {
            let reason = format!("no {}; run cargo xtask tesseract", path.display());
            if std::env::var("THELEMAIL_OCR").as_deref() == Ok("require") {
                panic!("{reason}");
            }
            eprintln!("skipping OCR: {reason}");
            false
        }
    }
}

struct Helper {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    replies: Receiver<(Reply, Vec<u8>)>,
}

impl Helper {
    fn start(file: &str, mime: &str, langs: &str, tessdata: &[&str]) -> (Self, Reply, Vec<u8>) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_thelemail-preview"))
            .env("THELEMAIL_PREVIEW_UNCONFINED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn helper");
        let mut stdin = BufWriter::new(child.stdin.take().unwrap());
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, replies) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(frame)) = read_reply(&mut stdout) {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        assert!(matches!(
            replies.recv_timeout(WAIT),
            Ok((Reply::Ready { .. }, _))
        ));
        for lang in tessdata {
            let data = std::fs::read(
                bin_dir()
                    .join("tessdata")
                    .join(format!("{lang}.traineddata")),
            )
            .unwrap();
            let request = Request::Tessdata {
                lang: (*lang).to_owned(),
                bytes: data.len() as u32,
            };
            write_frame(&mut stdin, &request, &data).unwrap();
        }
        let bytes = std::fs::read(fixtures().join(file)).unwrap();
        let request = Request::Scan {
            bytes: bytes.len() as u32,
            filename: file.to_owned(),
            mime: mime.to_owned(),
            langs: langs.to_owned(),
        };
        write_frame(&mut stdin, &request, &bytes).unwrap();
        let (reply, payload) = replies.recv_timeout(WAIT).expect("scan reply");
        (
            Self {
                child,
                stdin,
                replies,
            },
            reply,
            payload,
        )
    }

    fn scan(file: &str, mime: &str, langs: &str) -> Self {
        let wanted: Vec<&str> = langs.split('+').collect();
        let (helper, reply, _) = Self::start(file, mime, langs, &wanted);
        assert_eq!(reply, Reply::Scanning, "{file}");
        helper
    }

    fn next(&mut self, from: u32) -> OcrPage {
        write_frame(&mut self.stdin, &Request::Next { from }, &[]).unwrap();
        match self.replies.recv_timeout(WAIT) {
            Ok((Reply::Recognized { .. }, payload)) => serde_json::from_slice(&payload).unwrap(),
            other => panic!("expected a recognized page, got {other:?}"),
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn normalize(text: &str) -> Vec<char> {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .collect()
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(prev + usize::from(ca != cb));
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

fn cer(expected: &str, got: &str) -> f64 {
    let want = normalize(expected);
    distance(&want, &normalize(got)) as f64 / want.len() as f64
}

fn cases() -> (f64, Vec<Value>) {
    let text = std::fs::read_to_string(fixtures().join("cases.json")).unwrap();
    let doc: Value = serde_json::from_str(&text).unwrap();
    (
        doc["tolerance"]["cer"].as_f64().unwrap(),
        doc["cases"].as_array().unwrap().clone(),
    )
}

fn case(file: &str) -> Value {
    cases().1.into_iter().find(|c| c["file"] == file).unwrap()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap()
}

fn check(file: &str, want: &Value, text: &str, tolerance: f64) {
    let rate = cer(str_of(want, "text"), text);
    eprintln!("{file} page {}: cer {rate:.4}", want["page"]);
    assert!(rate <= tolerance, "{file}: cer {rate} for {text:?}");
    for probe in want["probes"].as_array().unwrap() {
        let probe = probe.as_str().unwrap();
        assert!(text.contains(probe), "{file}: {probe} not in {text:?}");
    }
}

#[test]
fn every_image_reads_within_tolerance() {
    if !available() {
        return;
    }
    let (tolerance, cases) = cases();
    for c in cases
        .iter()
        .filter(|c| c.get("limit").is_none() && !str_of(c, "mime").contains("pdf"))
    {
        let file = str_of(c, "file");
        let started = Instant::now();
        let mut helper = Helper::scan(file, str_of(c, "mime"), str_of(c, "lang"));
        match helper.next(1) {
            OcrPage::Page {
                page,
                pages,
                text,
                confidence,
                reduced,
                image,
            } => {
                assert_eq!((page, pages, reduced, image), (1, 1, false, true), "{file}");
                assert!(confidence <= 100);
                check(file, &c["pages"][0], &text, tolerance);
                eprintln!("{file}: confidence {confidence}, {:?}", started.elapsed());
            }
            other => panic!("{file}: {other:?}"),
        }
        assert_eq!(helper.next(2), OcrPage::Done { pages: 1 }, "{file}");
    }
}

#[test]
fn a_scanned_pdf_reads_page_by_page_in_order() {
    if !available() {
        return;
    }
    let (tolerance, _) = cases();
    let c = case("scan.pdf");
    let mut helper = Helper::scan("scan.pdf", str_of(&c, "mime"), str_of(&c, "lang"));
    let mut from = 1;
    for want in c["pages"].as_array().unwrap() {
        match helper.next(from) {
            OcrPage::Page {
                page,
                pages,
                text,
                image,
                ..
            } => {
                assert_eq!(u64::from(page), want["page"].as_u64().unwrap());
                assert_eq!((pages, image), (2, false));
                check("scan.pdf", want, &text, tolerance);
                from = page + 1;
            }
            other => panic!("scan.pdf: {other:?}"),
        }
    }
    assert_eq!(helper.next(from), OcrPage::Done { pages: 2 });
}

#[test]
fn a_long_scan_walks_its_pages_one_at_a_time() {
    if !available() {
        return;
    }
    let c = case("long-scan.pdf");
    let mut helper = Helper::scan("long-scan.pdf", str_of(&c, "mime"), str_of(&c, "lang"));
    for from in 1..=3 {
        match helper.next(from) {
            OcrPage::Page {
                page, pages, text, ..
            } => {
                assert_eq!((page, pages), (from, 60));
                assert!(text.contains("QX4471"), "{text:?}");
            }
            other => panic!("long-scan.pdf: {other:?}"),
        }
    }
    assert!(matches!(helper.next(60), OcrPage::Page { page: 60, .. }));
    assert_eq!(helper.next(61), OcrPage::Done { pages: 60 });
}

#[test]
fn an_oversized_image_is_scaled_and_says_so() {
    if !available() {
        return;
    }
    let c = case("oversized.png");
    let mut helper = Helper::scan("oversized.png", str_of(&c, "mime"), str_of(&c, "lang"));
    match helper.next(1) {
        OcrPage::Page { reduced, text, .. } => {
            assert!(reduced);
            assert!(text.contains("QX4471"), "{text:?}");
        }
        other => panic!("oversized.png: {other:?}"),
    }
}

#[test]
fn recognition_is_narrowed_to_the_languages_asked_for() {
    if !available() {
        return;
    }
    let mut helper = Helper::scan("rus.webp", "image/webp", "eng");
    match helper.next(1) {
        OcrPage::Page { text, .. } => assert!(!text.contains("Каллоуэй"), "{text:?}"),
        other => panic!("rus.webp: {other:?}"),
    }
}

#[test]
fn missing_language_data_leaves_ocr_unavailable() {
    if !available() {
        return;
    }
    let (_helper, reply, _) = Helper::start("eng.png", "image/png", "eng+deu", &["eng"]);
    assert_eq!(reply, Reply::OcrUnavailable);
}

#[test]
fn a_file_that_cannot_be_scanned_is_answered_at_once() {
    if !available() {
        return;
    }
    let (_helper, reply, payload) =
        Helper::start("cases.json", "application/json", "eng", &["eng"]);
    assert!(matches!(reply, Reply::Recognized { .. }));
    let page: OcrPage = serde_json::from_slice(&payload).unwrap();
    assert_eq!(page, OcrPage::Unsupported);
}

#[test]
fn unknown_language_data_ends_the_session() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_thelemail-preview"))
        .env("THELEMAIL_PREVIEW_UNCONFINED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = BufWriter::new(child.stdin.take().unwrap());
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    assert!(matches!(
        read_reply(&mut stdout),
        Ok(Some((Reply::Ready { .. }, _)))
    ));
    let request = Request::Tessdata {
        lang: "xyz".into(),
        bytes: 1,
    };
    write_frame(&mut stdin, &request, b"x").unwrap();
    assert!(matches!(read_reply(&mut stdout), Ok(None)));
    let _ = child.wait();
}
