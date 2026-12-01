#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use thelemail_preview_host::{Event, Session};

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn built_helper() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("thelemail-preview");
    assert!(
        path.is_file(),
        "build thelemail-preview first: {}",
        path.display()
    );
    path
}

struct Copied(PathBuf);

impl std::ops::Deref for Copied {
    type Target = PathBuf;

    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Copied {
    fn drop(&mut self) {
        if let Some(dir) = self.0.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn copy(sign: bool) -> Copied {
    let dir = std::env::temp_dir().join(format!(
        "thelemail-preview-host-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("thelemail-preview");
    std::fs::copy(built_helper(), &path).unwrap();
    let mut codesign = Command::new("codesign");
    codesign.args(["--force", "--sign", "-"]);
    if sign {
        codesign
            .arg("--entitlements")
            .arg(root().join("app/macos/preview.entitlements"));
    }
    assert!(codesign.arg(&path).status().unwrap().success());
    Copied(path)
}

fn fixture(name: &str) -> Arc<Vec<u8>> {
    Arc::new(std::fs::read(root().join("fixtures/pdf").join(name)).unwrap())
}

fn next(events: &async_channel::Receiver<Event>) -> Event {
    let (tx, rx) = std::sync::mpsc::channel();
    let events = events.clone();
    std::thread::spawn(move || {
        let _ = tx.send(events.recv_blocking());
    });
    rx.recv_timeout(Duration::from_secs(30))
        .expect("no event")
        .expect("channel closed")
}

fn running(path: &Path) -> bool {
    Command::new("pgrep")
        .arg("-f")
        .arg(path)
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false)
}

fn wait_until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn a_sandboxed_helper_opens_and_renders_pages() {
    let helper = copy(true);
    let (session, events) = Session::open(helper.to_path_buf(), fixture("plain.pdf"));
    let Event::Opened(sizes) = next(&events) else {
        panic!("not opened");
    };
    assert_eq!(sizes.len(), 3);
    session.render(1, 2, 0.5);
    let Event::Page {
        id,
        width,
        height,
        bgra,
    } = next(&events)
    else {
        panic!("no page");
    };
    assert_eq!((id, width, height), (1, 297, 421));
    assert_eq!(bgra.len(), (width * height * 4) as usize);
}

#[test]
fn password_protected_documents_are_reported() {
    let helper = copy(true);
    let (_session, events) = Session::open(helper.to_path_buf(), fixture("locked.pdf"));
    assert_eq!(next(&events), Event::Password);
}

#[test]
fn a_damaged_document_fails() {
    let helper = copy(true);
    let (_session, events) = Session::open(
        helper.to_path_buf(),
        Arc::new(b"%PDF-1.7 nonsense".to_vec()),
    );
    assert_eq!(next(&events), Event::Failed);
}

#[test]
fn an_unsandboxed_helper_never_receives_the_document() {
    let helper = copy(false);
    let (session, events) = Session::open(helper.to_path_buf(), fixture("plain.pdf"));
    assert_eq!(next(&events), Event::Failed);
    session.render(1, 0, 1.0);
    assert_eq!(next(&events), Event::PageFailed { id: 1 });
}

#[test]
fn a_missing_helper_fails() {
    let (_session, events) = Session::open(
        PathBuf::from("/nonexistent/thelemail-preview"),
        fixture("plain.pdf"),
    );
    assert_eq!(next(&events), Event::Failed);
}

#[test]
fn cancelled_pages_are_never_delivered() {
    let helper = copy(true);
    let (session, events) = Session::open(helper.to_path_buf(), fixture("plain.pdf"));
    assert!(matches!(next(&events), Event::Opened(_)));
    session.render(1, 0, 2.0);
    session.cancel(1);
    session.render(2, 1, 0.25);
    assert!(matches!(next(&events), Event::Page { id: 2, .. }));
    assert!(events.try_recv().is_err());
}

#[test]
fn a_killed_helper_fails_its_pages_and_comes_back() {
    let path = copy(true);
    let (session, events) = Session::open(path.to_path_buf(), fixture("plain.pdf"));
    assert!(matches!(next(&events), Event::Opened(_)));
    session.render(1, 0, 8.0);
    assert!(
        Command::new("pkill")
            .arg("-9")
            .arg("-f")
            .arg(&*path)
            .status()
            .unwrap()
            .success()
    );
    match next(&events) {
        Event::PageFailed { id: 1 } | Event::Page { id: 1, .. } => {}
        other => panic!("{other:?}"),
    }
    session.render(2, 0, 0.25);
    assert!(matches!(next(&events), Event::Page { id: 2, .. }));
}

#[test]
fn closing_the_session_ends_the_helper() {
    let path = copy(true);
    let (session, events) = Session::open(path.to_path_buf(), fixture("plain.pdf"));
    assert!(matches!(next(&events), Event::Opened(_)));
    assert!(running(&path));
    drop(session);
    assert!(wait_until(|| !running(&path)));
}
