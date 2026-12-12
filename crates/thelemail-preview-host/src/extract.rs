use std::io::{BufReader, BufWriter};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use thelemail_preview_proto::{
    MAX_INPUT, MAX_MIME, MAX_NAME, Reply, Request, clip, read_reply, write_frame,
};

use crate::launch;

const READY: Duration = Duration::from_secs(10);

#[derive(Debug, PartialEq, Eq)]
pub enum Extraction {
    Done(Vec<u8>),
    TimedOut,
    Crashed,
    Unavailable,
}

pub fn extract(
    helper: &Path,
    bytes: &[u8],
    filename: &str,
    mime: &str,
    deadline: Duration,
) -> Extraction {
    let Ok(len) = u32::try_from(bytes.len()) else {
        return Extraction::Crashed;
    };
    if bytes.len() > MAX_INPUT {
        return Extraction::Crashed;
    }
    let Ok(mut launched) = launch::launch(helper) else {
        return Extraction::Unavailable;
    };
    let (tx, rx) = mpsc::channel();
    let mut stdout = BufReader::new(launched.stdout);
    let reader = thread::Builder::new()
        .name("attachment-text-read".into())
        .spawn(move || {
            while let Ok(Some(frame)) = read_reply(&mut stdout) {
                if tx.send(frame).is_err() {
                    return;
                }
            }
        });
    let outcome = if reader.is_err() {
        Extraction::Unavailable
    } else {
        converse(
            &rx,
            &mut BufWriter::new(launched.stdin),
            bytes,
            len,
            filename,
            mime,
            deadline,
        )
    };
    launched.handle.kill();
    outcome
}

fn converse(
    rx: &mpsc::Receiver<(Reply, Vec<u8>)>,
    stdin: &mut impl std::io::Write,
    bytes: &[u8],
    len: u32,
    filename: &str,
    mime: &str,
    deadline: Duration,
) -> Extraction {
    match rx.recv_timeout(READY) {
        Ok((Reply::Ready { confined: true }, _)) => {}
        _ => return Extraction::Unavailable,
    }
    let request = Request::Extract {
        bytes: len,
        filename: clip(filename, MAX_NAME),
        mime: clip(mime, MAX_MIME),
    };
    if write_frame(stdin, &request, bytes).is_err() {
        return Extraction::Crashed;
    }
    let until = Instant::now() + deadline;
    match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
        Ok((Reply::Extracted { .. }, payload)) => Extraction::Done(payload),
        Ok(_) | Err(RecvTimeoutError::Disconnected) => Extraction::Crashed,
        Err(RecvTimeoutError::Timeout) => Extraction::TimedOut,
    }
}
