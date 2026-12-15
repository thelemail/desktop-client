mod alloc;
mod probe;
mod render;

use std::io::{self, BufWriter, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::thread;
use std::time::Duration;

use hayro::RenderCache;
use hayro::hayro_interpret::InterpreterSettings;
use thelemail_preview_proto::{Reply, Request, encode_sizes, read_request, write_frame};

#[global_allocator]
static GLOBAL: alloc::Capped = alloc::Capped::new();

const IDLE: Duration = Duration::from_secs(60);

type Frame = (Request, Vec<u8>);

fn unconfined_allowed() -> bool {
    cfg!(debug_assertions) && std::env::var_os("THELEMAIL_PREVIEW_UNCONFINED").is_some()
}

fn send(out: &mut impl Write, reply: &Reply, payload: &[u8]) -> bool {
    write_frame(out, reply, payload).is_ok()
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let confined = probe::confined();
    let mut out = BufWriter::new(io::stdout().lock());
    if !send(&mut out, &Reply::Ready { confined }, &[]) || !(confined || unconfined_allowed()) {
        std::process::exit(3);
    }
    let (tx, rx) = mpsc::channel::<Frame>();
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(Some(frame)) = read_request(&mut input) {
            if tx.send(frame).is_err() {
                break;
            }
        }
    });
    serve(&rx, &mut out);
    std::process::exit(0);
}

fn extract(out: &mut impl Write, bytes: &[u8], filename: &str, mime: &str) {
    let text = thelemail_files::extract_file(bytes, filename, mime, thelemail_files::LIMITS);
    let Ok(json) = serde_json::to_vec(&text) else {
        return;
    };
    let Ok(len) = u32::try_from(json.len()) else {
        return;
    };
    send(out, &Reply::Extracted { bytes: len }, &json);
}

fn serve(rx: &Receiver<Frame>, out: &mut impl Write) {
    let bytes = match rx.recv_timeout(IDLE) {
        Ok((Request::Open { .. }, bytes)) => bytes,
        Ok((Request::Extract { filename, mime, .. }, bytes)) => {
            extract(out, &bytes, &filename, &mime);
            return;
        }
        _ => return,
    };
    let pdf = match render::open(bytes) {
        render::Opened::Document(pdf) => pdf,
        render::Opened::Password => {
            send(out, &Reply::Password, &[]);
            return;
        }
        render::Opened::Failed => {
            send(out, &Reply::Failed, &[]);
            return;
        }
    };
    let Some(sizes) = render::sizes(&pdf) else {
        send(out, &Reply::Failed, &[]);
        return;
    };
    let opened = Reply::Opened {
        pages: sizes.len() as u32,
    };
    if !send(out, &opened, &encode_sizes(&sizes)) {
        return;
    }
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let mut queue: Vec<(u64, u32, f32)> = Vec::new();
    loop {
        if queue.is_empty() {
            match rx.recv_timeout(IDLE) {
                Ok(frame) => apply(frame, &mut queue),
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
            }
        }
        loop {
            match rx.try_recv() {
                Ok(frame) => apply(frame, &mut queue),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let Some((id, page, scale)) = queue.pop() else {
            continue;
        };
        let sent = match render::page(&pdf, &cache, &settings, page as usize, scale) {
            Some(bitmap) => send(
                out,
                &Reply::Page {
                    id,
                    width: bitmap.width,
                    height: bitmap.height,
                },
                &bitmap.bgra,
            ),
            None => send(out, &Reply::PageFailed { id }, &[]),
        };
        if !sent {
            return;
        }
    }
}

fn apply((request, _): Frame, queue: &mut Vec<(u64, u32, f32)>) {
    match request {
        Request::Render { id, page, scale } => {
            queue.retain(|(queued, ..)| *queued != id);
            queue.push((id, page, scale));
        }
        Request::Cancel { id } => queue.retain(|(queued, ..)| *queued != id),
        Request::Open { .. }
        | Request::Extract { .. }
        | Request::Tessdata { .. }
        | Request::Scan { .. }
        | Request::Next { .. } => {}
    }
}
