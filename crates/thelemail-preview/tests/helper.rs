use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use thelemail_preview_proto::{Reply, Request, decode_sizes, read_reply, write_frame};

const WAIT: Duration = Duration::from_secs(30);

struct Helper {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    replies: Receiver<(Reply, Vec<u8>)>,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Opened(Vec<(f32, f32)>),
    Password,
    Failed,
    Gone,
}

fn signed_binary() -> PathBuf {
    std::env::var_os("THELEMAIL_PREVIEW_SIGNED")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_thelemail-preview")))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/pdf")
        .join(name)
}

impl Helper {
    fn spawn_with(binary: &Path, unconfined: bool) -> (Self, bool) {
        let mut cmd = Command::new(binary);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if unconfined {
            cmd.env("THELEMAIL_PREVIEW_UNCONFINED", "1");
        }
        let mut child = cmd.spawn().expect("spawn helper");
        let stdin = Some(BufWriter::new(child.stdin.take().unwrap()));
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, replies) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(frame)) = read_reply(&mut stdout) {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        });
        let mut helper = Self {
            child,
            stdin,
            replies,
        };
        let confined = match helper.next() {
            Some((Reply::Ready { confined }, _)) => confined,
            other => panic!("expected ready, got {other:?}"),
        };
        (helper, confined)
    }

    fn spawn() -> Self {
        Self::spawn_with(Path::new(env!("CARGO_BIN_EXE_thelemail-preview")), true).0
    }

    fn spawn_signed() -> Self {
        Self::spawn_with(&signed_binary(), false).0
    }

    fn next(&mut self) -> Option<(Reply, Vec<u8>)> {
        match self.replies.recv_timeout(WAIT) {
            Ok(frame) => Some(frame),
            Err(_) => {
                let _ = self.child.kill();
                None
            }
        }
    }

    fn send(&mut self, request: &Request, payload: &[u8]) -> bool {
        self.stdin
            .as_mut()
            .is_some_and(|stdin| write_frame(stdin, request, payload).is_ok())
    }

    fn open(&mut self, bytes: &[u8]) -> Outcome {
        let request = Request::Open {
            bytes: bytes.len() as u32,
        };
        if !self.send(&request, bytes) {
            return Outcome::Gone;
        }
        match self.next() {
            Some((Reply::Opened { .. }, payload)) => {
                Outcome::Opened(decode_sizes(&payload).expect("sizes"))
            }
            Some((Reply::Password, _)) => Outcome::Password,
            Some((Reply::Failed, _)) => Outcome::Failed,
            None => Outcome::Gone,
            Some(other) => panic!("unexpected {other:?}"),
        }
    }

    fn extract(&mut self, bytes: &[u8], filename: &str, mime: &str) -> serde_json::Value {
        let request = Request::Extract {
            bytes: bytes.len() as u32,
            filename: filename.into(),
            mime: mime.into(),
        };
        assert!(self.send(&request, bytes));
        match self.next() {
            Some((Reply::Extracted { .. }, payload)) => {
                serde_json::from_slice(&payload).expect("file text")
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    fn render(&mut self, id: u64, page: u32, scale: f32) -> Option<(Reply, Vec<u8>)> {
        if !self.send(&Request::Render { id, page, scale }, &[]) {
            return None;
        }
        self.next()
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn renders_every_page_at_the_requested_scale() {
    let bytes = std::fs::read(fixture("plain.pdf")).unwrap();
    let mut helper = Helper::spawn();
    let Outcome::Opened(sizes) = helper.open(&bytes) else {
        panic!("plain.pdf did not open");
    };
    assert_eq!(sizes, vec![(612.0, 792.0), (842.0, 595.0), (595.0, 842.0)]);
    for (index, (w, h)) in sizes.iter().enumerate() {
        let (reply, bgra) = helper.render(index as u64, index as u32, 0.5).unwrap();
        let Reply::Page { id, width, height } = reply else {
            panic!("page {index} failed: {reply:?}");
        };
        assert_eq!(id, index as u64);
        assert_eq!((width, height), ((w * 0.5) as u32, (h * 0.5) as u32));
        assert_eq!(bgra[..4], [255, 255, 255, 255]);
        assert!(bgra.as_chunks::<4>().0.iter().any(|p| p[0] < 128));
    }
}

#[test]
fn a_page_outside_the_document_fails_alone() {
    let bytes = std::fs::read(fixture("plain.pdf")).unwrap();
    let mut helper = Helper::spawn();
    assert!(matches!(helper.open(&bytes), Outcome::Opened(_)));
    let (reply, _) = helper.render(9, 99, 1.0).unwrap();
    assert_eq!(reply, Reply::PageFailed { id: 9 });
    let (reply, _) = helper.render(10, 0, 0.25).unwrap();
    assert!(matches!(reply, Reply::Page { id: 10, .. }));
}

#[test]
fn huge_scales_are_capped_to_the_pixel_budget() {
    let bytes = std::fs::read(fixture("plain.pdf")).unwrap();
    let mut helper = Helper::spawn();
    assert!(matches!(helper.open(&bytes), Outcome::Opened(_)));
    let (reply, _) = helper.render(1, 0, 1000.0).unwrap();
    let Reply::Page { width, height, .. } = reply else {
        panic!("{reply:?}");
    };
    assert!(u64::from(width) * u64::from(height) <= thelemail_preview_proto::MAX_PIXELS);
}

#[test]
fn password_protected_documents_are_reported() {
    let bytes = std::fs::read(fixture("locked.pdf")).unwrap();
    assert_eq!(Helper::spawn().open(&bytes), Outcome::Password);
}

#[test]
fn garbage_is_a_failure() {
    assert_eq!(Helper::spawn().open(b"not a pdf at all"), Outcome::Failed);
    assert_eq!(Helper::spawn().open(&[]), Outcome::Failed);
}

#[test]
fn the_helper_exits_when_its_input_closes() {
    let mut helper = Helper::spawn();
    helper.stdin = None;
    let status = helper.child.wait().unwrap();
    assert!(status.success());
}

#[test]
fn an_unconfined_helper_refuses_to_start_without_the_override() {
    let (mut helper, confined) =
        Helper::spawn_with(Path::new(env!("CARGO_BIN_EXE_thelemail-preview")), false);
    if confined {
        return;
    }
    assert!(helper.next().is_none());
    assert!(!helper.child.wait().unwrap().success());
}

struct Mutator(u64);

impl Mutator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn mutate(&mut self, seed: &[u8]) -> Vec<u8> {
        let mut bytes = seed.to_vec();
        match self.below(5) {
            0 => {
                for _ in 0..1 + self.below(64) {
                    let at = self.below(bytes.len());
                    bytes[at] = self.next() as u8;
                }
            }
            1 => bytes.truncate(self.below(bytes.len())),
            2 => {
                let at = self.below(bytes.len());
                let len = self.below(bytes.len() - at);
                bytes.drain(at..at + len);
            }
            3 => {
                let at = self.below(bytes.len());
                let len = self.below(4096).min(bytes.len() - at);
                let chunk = bytes[at..at + len].to_vec();
                let to = self.below(bytes.len());
                bytes.splice(to..to, chunk);
            }
            _ => {
                let tokens: [&[u8]; 8] = [
                    b"obj",
                    b"endobj",
                    b"stream",
                    b"/Length 999999999",
                    b"<<<<<<<<",
                    b"9999999999 0 R",
                    b"/Filter /FlateDecode",
                    b"[[[[[[[[",
                ];
                for _ in 0..1 + self.below(8) {
                    let at = self.below(bytes.len());
                    let token = tokens[self.below(tokens.len())];
                    bytes.splice(at..at, token.iter().copied());
                }
            }
        }
        bytes
    }
}

#[test]
fn malformed_documents_only_ever_fail_inside_the_helper() {
    if !cfg!(debug_assertions) {
        return;
    }
    let cases: usize = std::env::var("THELEMAIL_PDF_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let seeds = [
        std::fs::read(fixture("plain.pdf")).unwrap(),
        std::fs::read(fixture("locked.pdf")).unwrap(),
    ];
    let mut mutator = Mutator(0x7468_656c_656d_6169);
    let (mut opened, mut failed, mut gone) = (0, 0, 0);
    for case in 0..cases {
        let bytes = mutator.mutate(&seeds[case % seeds.len()]);
        let mut helper = Helper::spawn();
        match helper.open(&bytes) {
            Outcome::Opened(sizes) => {
                opened += 1;
                for page in 0..sizes.len().min(3) as u32 {
                    match helper.render(u64::from(page), page, 0.25) {
                        Some((Reply::Page { .. } | Reply::PageFailed { .. }, _)) => {}
                        None => {
                            gone += 1;
                            break;
                        }
                        Some(other) => panic!("case {case}: unexpected {other:?}"),
                    }
                }
            }
            Outcome::Password | Outcome::Failed => failed += 1,
            Outcome::Gone => gone += 1,
        }
    }
    eprintln!("{cases} cases: {opened} opened, {failed} refused, {gone} helper exits");
    assert_eq!(opened + failed + gone, cases);
    assert!(opened > 0 && failed > 0);
}

#[test]
#[ignore]
fn the_signed_helper_is_confined() {
    let (mut helper, confined) = Helper::spawn_with(&signed_binary(), false);
    assert!(
        confined,
        "the helper can reach the network or the home folder"
    );
    let bytes = std::fs::read(fixture("plain.pdf")).unwrap();
    assert!(matches!(helper.open(&bytes), Outcome::Opened(_)));
    assert!(matches!(
        helper.render(1, 0, 1.0),
        Some((Reply::Page { .. }, _))
    ));
}

#[test]
#[ignore]
fn renders_a_folder_for_comparison() {
    let (Some(input), Some(output)) = (
        std::env::var_os("THELEMAIL_PDF_CORPUS"),
        std::env::var_os("THELEMAIL_PDF_OUT"),
    ) else {
        return;
    };
    let output = PathBuf::from(output);
    std::fs::create_dir_all(&output).unwrap();
    let mut entries: Vec<_> = std::fs::read_dir(input)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "pdf"))
        .collect();
    entries.sort();
    for (n, path) in entries.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap();
        let mut helper = Helper::spawn_signed();
        let started = std::time::Instant::now();
        let outcome = helper.open(&bytes);
        let Outcome::Opened(sizes) = outcome else {
            eprintln!("{n} {}: {outcome:?}", path.display());
            continue;
        };
        for page in 0..sizes.len().min(2) as u32 {
            let scale = 150.0 / 72.0;
            match helper.render(u64::from(page), page, scale) {
                Some((Reply::Page { width, height, .. }, bgra)) => {
                    let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
                    for px in bgra.as_chunks::<4>().0 {
                        ppm.extend_from_slice(&[px[2], px[1], px[0]]);
                    }
                    std::fs::write(output.join(format!("{n}-{}.ppm", page + 1)), ppm).unwrap();
                }
                other => eprintln!("{n} page {page}: {:?}", other.map(|f| f.0)),
            }
        }
        eprintln!(
            "{n} {} pages={} {:?}",
            path.display(),
            sizes.len(),
            started.elapsed()
        );
    }
}

#[test]
fn attachment_text_comes_back_with_its_places() {
    let text = Helper::spawn().extract(b"Tide tables\nBerth seven", "notes.txt", "text/plain");
    assert_eq!(
        text,
        serde_json::json!({
            "state": "complete",
            "parts": [{ "place": "lines:1-2", "text": "Tide tables\nBerth seven" }],
            "warnings": 0
        })
    );
}

#[test]
fn a_pdf_is_read_page_by_page_and_a_locked_one_reported() {
    let bytes = std::fs::read(fixture("plain.pdf")).unwrap();
    let text = Helper::spawn().extract(&bytes, "plain.pdf", "application/pdf");
    assert_eq!(text["state"], "complete");
    let locked = std::fs::read(fixture("locked.pdf")).unwrap();
    let text = Helper::spawn().extract(&locked, "locked.pdf", "application/pdf");
    assert_eq!(text["state"], "password_required");
}

#[test]
fn the_helper_exits_after_one_extraction() {
    let mut helper = Helper::spawn();
    helper.extract(b"once", "a.txt", "text/plain");
    assert!(helper.child.wait().unwrap().success());
}
