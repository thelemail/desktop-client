use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use sha2::{Digest, Sha256};
use thelemail_preview_proto::{
    MAX_INPUT, MAX_MIME, MAX_NAME, MAX_TESSDATA, OcrPage, Reply, Request, clip, ocr_langs,
    read_reply, write_frame,
};

use crate::launch::{self, Handle};

const READY: Duration = Duration::from_secs(10);

pub const TESSDATA: [(&str, u64, &str); 5] = [
    (
        "eng",
        4_113_088,
        "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
    ),
    (
        "por",
        1_982_756,
        "c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb",
    ),
    (
        "rus",
        3_861_738,
        "e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225",
    ),
    (
        "fra",
        1_130_365,
        "ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca",
    ),
    (
        "deu",
        1_525_436,
        "19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TessdataError {
    Missing(String),
    Mismatch(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanError {
    Unavailable,
    Crashed,
    TimedOut,
}

fn tessdata_dirs() -> Vec<PathBuf> {
    let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        dirs.push(dir.join("../Resources/tessdata"));
    }
    dirs.push(dir.join("tessdata"));
    if let Some(up) = dir.parent() {
        dirs.push(up.join("tessdata"));
    }
    dirs
}

fn verified(bytes: &[u8], size: u64, sha256: &str) -> bool {
    bytes.len() as u64 == size && hex::encode(Sha256::digest(bytes)) == sha256
}

pub fn tessdata(langs: &str) -> Result<Vec<(String, Vec<u8>)>, TessdataError> {
    let dirs = tessdata_dirs();
    ocr_langs(langs)
        .into_iter()
        .map(|lang| {
            let (_, size, sha256) = TESSDATA
                .iter()
                .find(|(l, ..)| *l == lang)
                .ok_or_else(|| TessdataError::Missing(lang.to_owned()))?;
            let file = format!("{lang}.traineddata");
            let path = dirs
                .iter()
                .map(|d| d.join(&file))
                .find(|p| p.is_file())
                .ok_or_else(|| TessdataError::Missing(lang.to_owned()))?;
            let bytes =
                std::fs::read(&path).map_err(|_| TessdataError::Missing(lang.to_owned()))?;
            if !verified(&bytes, *size, sha256) {
                return Err(TessdataError::Mismatch(lang.to_owned()));
            }
            Ok((lang.to_owned(), bytes))
        })
        .collect()
}

pub struct Scan {
    rx: Receiver<(Reply, Vec<u8>)>,
    stdin: BufWriter<Box<dyn Write + Send>>,
    handle: Handle,
    pending: Option<OcrPage>,
    dead: bool,
}

fn page(payload: &[u8]) -> Result<OcrPage, ScanError> {
    serde_json::from_slice(payload).map_err(|_| ScanError::Crashed)
}

impl Scan {
    pub fn start(
        helper: &Path,
        tessdata: &[(String, Vec<u8>)],
        bytes: &[u8],
        filename: &str,
        mime: &str,
        langs: &str,
        wait: Duration,
    ) -> Result<Scan, ScanError> {
        if bytes.len() > MAX_INPUT || tessdata.iter().any(|(_, d)| d.len() > MAX_TESSDATA) {
            return Err(ScanError::Crashed);
        }
        let len = u32::try_from(bytes.len()).map_err(|_| ScanError::Crashed)?;
        let launched = launch::launch(helper).map_err(|_| ScanError::Unavailable)?;
        let (tx, rx) = mpsc::channel();
        let mut stdout = BufReader::new(launched.stdout);
        let mut scan = Scan {
            rx,
            stdin: BufWriter::new(launched.stdin),
            handle: launched.handle,
            pending: None,
            dead: false,
        };
        thread::Builder::new()
            .name("attachment-ocr-read".into())
            .spawn(move || {
                while let Ok(Some(frame)) = read_reply(&mut stdout) {
                    if tx.send(frame).is_err() {
                        return;
                    }
                }
            })
            .map_err(|_| ScanError::Unavailable)?;
        match scan.rx.recv_timeout(READY) {
            Ok((Reply::Ready { confined: true }, _)) => {}
            _ => return Err(ScanError::Unavailable),
        }
        for (lang, data) in tessdata {
            let request = Request::Tessdata {
                lang: lang.clone(),
                bytes: data.len() as u32,
            };
            if write_frame(&mut scan.stdin, &request, data).is_err() {
                return Err(ScanError::Crashed);
            }
        }
        let request = Request::Scan {
            bytes: len,
            filename: clip(filename, MAX_NAME),
            mime: clip(mime, MAX_MIME),
            langs: ocr_langs(langs).join("+"),
        };
        if write_frame(&mut scan.stdin, &request, bytes).is_err() {
            return Err(ScanError::Crashed);
        }
        match scan.rx.recv_timeout(wait) {
            Ok((Reply::Scanning, _)) => Ok(scan),
            Ok((Reply::OcrUnavailable, _)) => Err(ScanError::Unavailable),
            Ok((Reply::Recognized { .. }, payload)) => {
                scan.pending = Some(page(&payload)?);
                scan.dead = true;
                Ok(scan)
            }
            Ok(_) | Err(RecvTimeoutError::Disconnected) => Err(ScanError::Crashed),
            Err(RecvTimeoutError::Timeout) => Err(ScanError::TimedOut),
        }
    }

    pub fn next(&mut self, from: u32, wait: Duration) -> Result<OcrPage, ScanError> {
        if let Some(page) = self.pending.take() {
            return Ok(page);
        }
        if self.dead {
            return Err(ScanError::Crashed);
        }
        let outcome = self.ask(from, wait);
        if outcome.is_err() {
            self.dead = true;
            self.handle.kill();
        }
        outcome
    }

    fn ask(&mut self, from: u32, wait: Duration) -> Result<OcrPage, ScanError> {
        if write_frame(&mut self.stdin, &Request::Next { from }, &[]).is_err() {
            return Err(ScanError::Crashed);
        }
        match self.rx.recv_timeout(wait) {
            Ok((Reply::Recognized { .. }, payload)) => page(&payload),
            Ok(_) | Err(RecvTimeoutError::Disconnected) => Err(ScanError::Crashed),
            Err(RecvTimeoutError::Timeout) => Err(ScanError::TimedOut),
        }
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.handle.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pins_match_the_shared_manifest() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/search/ocr/manifest.json");
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let pinned: Vec<(String, u64, String)> = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["source"] == "tessdata")
            .map(|f| {
                (
                    f["path"]
                        .as_str()
                        .unwrap()
                        .trim_end_matches(".traineddata")
                        .to_owned(),
                    f["size"].as_u64().unwrap(),
                    f["sha256"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let ours: Vec<(String, u64, String)> = TESSDATA
            .iter()
            .map(|(l, s, h)| ((*l).to_owned(), *s, (*h).to_owned()))
            .collect();
        assert_eq!(ours, pinned);
        let langs: Vec<&str> = TESSDATA.iter().map(|(l, ..)| *l).collect();
        assert_eq!(langs, thelemail_preview_proto::OCR_LANGS);
    }

    #[test]
    fn tessdata_is_checked_by_size_and_digest() {
        let (_, size, sha256) = TESSDATA[0];
        assert!(!verified(b"short", size, sha256));
        assert!(!verified(&vec![0u8; size as usize], size, sha256));
    }

    #[test]
    fn a_scan_is_send() {
        fn send<T: Send>() {}
        send::<Scan>();
    }
}
