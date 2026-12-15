#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use thelemail_preview_host::{OcrPage, Scan, ScanError, TESSDATA};

const WAIT: Duration = Duration::from_secs(60);

fn bundled_helper() -> Option<PathBuf> {
    let reason = match std::env::var_os("THELEMAIL_PREVIEW_SIGNED") {
        Some(path) => {
            let path = PathBuf::from(path);
            if path.is_file() {
                return Some(path);
            }
            format!("no helper at {}", path.display())
        }
        None => "THELEMAIL_PREVIEW_SIGNED is not set; point it at Thelemail.app/Contents/MacOS/thelemail-preview".into(),
    };
    if std::env::var("THELEMAIL_OCR").as_deref() == Ok("require") {
        panic!("{reason}");
    }
    eprintln!("skipping bundled OCR: {reason}");
    None
}

fn bundled_tessdata(helper: &Path, langs: &[&str]) -> Vec<(String, Vec<u8>)> {
    let dir = helper.parent().unwrap().join("../Resources/tessdata");
    langs
        .iter()
        .map(|lang| {
            let bytes = std::fs::read(dir.join(format!("{lang}.traineddata"))).unwrap();
            let (_, size, _) = TESSDATA.iter().find(|(l, ..)| l == lang).unwrap();
            assert_eq!(bytes.len() as u64, *size);
            ((*lang).to_owned(), bytes)
        })
        .collect()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/search/ocr")
            .join(name),
    )
    .unwrap()
}

#[test]
fn the_confined_helper_reads_a_scan_with_the_bundled_libraries() {
    let Some(helper) = bundled_helper() else {
        return;
    };
    let data = bundled_tessdata(&helper, &["eng", "deu"]);
    let bytes = fixture("scan.pdf");
    let mut scan = Scan::start(
        &helper,
        &data,
        &bytes,
        "scan.pdf",
        "application/pdf",
        "eng+deu",
        WAIT,
    )
    .expect("scan starts");
    match scan.next(1, WAIT) {
        Ok(OcrPage::Page {
            page: 1,
            pages: 2,
            text,
            ..
        }) => assert!(text.contains("QX4471"), "{text:?}"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        scan.next(2, WAIT),
        Ok(OcrPage::Page { page: 2, .. })
    ));
    assert_eq!(scan.next(3, WAIT), Ok(OcrPage::Done { pages: 2 }));
}

#[test]
fn a_file_that_cannot_be_scanned_comes_back_as_a_page_state() {
    let Some(helper) = bundled_helper() else {
        return;
    };
    let data = bundled_tessdata(&helper, &["eng"]);
    let mut scan = Scan::start(
        &helper,
        &data,
        b"plain words",
        "notes.txt",
        "text/plain",
        "eng",
        WAIT,
    )
    .expect("scan starts");
    assert_eq!(scan.next(1, WAIT), Ok(OcrPage::Unsupported));
    assert_eq!(scan.next(2, WAIT), Err(ScanError::Crashed));
}

#[test]
fn missing_language_data_is_unavailable() {
    let Some(helper) = bundled_helper() else {
        return;
    };
    let bytes = fixture("eng.png");
    let outcome = Scan::start(&helper, &[], &bytes, "eng.png", "image/png", "eng", WAIT);
    assert_eq!(outcome.err(), Some(ScanError::Unavailable));
}

#[test]
fn a_page_past_its_deadline_times_out() {
    let Some(helper) = bundled_helper() else {
        return;
    };
    let data = bundled_tessdata(&helper, &["eng"]);
    let bytes = fixture("eng.png");
    let mut scan = Scan::start(&helper, &data, &bytes, "eng.png", "image/png", "eng", WAIT)
        .expect("scan starts");
    assert_eq!(
        scan.next(1, Duration::from_millis(1)),
        Err(ScanError::TimedOut)
    );
    assert_eq!(scan.next(1, WAIT), Err(ScanError::Crashed));
}

#[test]
fn an_unconfined_helper_is_refused() {
    let unsigned = std::env::current_exe()
        .unwrap()
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("thelemail-preview");
    if !unsigned.is_file() {
        eprintln!("skipping: build thelemail-preview first");
        return;
    }
    let outcome = Scan::start(&unsigned, &[], b"x", "a.png", "image/png", "eng", WAIT);
    assert_eq!(outcome.err(), Some(ScanError::Unavailable));
}
