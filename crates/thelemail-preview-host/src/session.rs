use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use thelemail_preview_proto::{Reply, Request, decode_sizes, read_reply, write_frame};

use crate::launch::{self, Handle};

const WATCHDOG: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(3600);
const MAX_CRASHES: u32 = 3;

pub type Bytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Opened(Vec<(f32, f32)>),
    Password,
    Failed,
    Page {
        id: u64,
        width: u32,
        height: u32,
        bgra: Vec<u8>,
    },
    PageFailed {
        id: u64,
    },
}

enum Msg {
    Render { id: u64, page: u32, scale: f32 },
    Cancel { id: u64 },
    Reply(u64, Option<(Reply, Vec<u8>)>),
    Close,
}

pub struct Session {
    tx: Sender<Msg>,
}

impl Session {
    pub fn open(helper: PathBuf, bytes: Bytes) -> (Self, async_channel::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let (events, receiver) = async_channel::unbounded();
        let replies = tx.clone();
        let fallback = events.clone();
        let spawned = thread::Builder::new()
            .name("pdf-preview".into())
            .spawn(move || {
                Supervisor::new(helper, bytes, replies, events).run(&rx);
            });
        if spawned.is_err() {
            let _ = fallback.try_send(Event::Failed);
        }
        (Self { tx }, receiver)
    }

    pub fn render(&self, id: u64, page: u32, scale: f32) {
        let _ = self.tx.send(Msg::Render { id, page, scale });
    }

    pub fn cancel(&self, id: u64) {
        let _ = self.tx.send(Msg::Cancel { id });
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Close);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Ready,
    Opening,
    Serving,
}

struct Running {
    generation: u64,
    phase: Phase,
    stdin: BufWriter<Box<dyn Write + Send>>,
    handle: Handle,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.handle.kill();
    }
}

struct Supervisor {
    helper: PathBuf,
    bytes: Bytes,
    replies: Sender<Msg>,
    events: async_channel::Sender<Event>,
    running: Option<Running>,
    generation: u64,
    opened: bool,
    dead: bool,
    crashes: u32,
    pending: HashMap<u64, (u32, f32)>,
    progress: Instant,
}

impl Supervisor {
    fn new(
        helper: PathBuf,
        bytes: Bytes,
        replies: Sender<Msg>,
        events: async_channel::Sender<Event>,
    ) -> Self {
        Self {
            helper,
            bytes,
            replies,
            events,
            running: None,
            generation: 0,
            opened: false,
            dead: false,
            crashes: 0,
            pending: HashMap::new(),
            progress: Instant::now(),
        }
    }

    fn run(mut self, rx: &Receiver<Msg>) {
        self.start();
        loop {
            let waiting = self
                .running
                .as_ref()
                .is_some_and(|r| r.phase != Phase::Serving || !self.pending.is_empty());
            let timeout = if waiting {
                WATCHDOG.saturating_sub(self.progress.elapsed())
            } else {
                IDLE
            };
            match rx.recv_timeout(timeout) {
                Ok(Msg::Close) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Render { id, page, scale }) => self.render(id, page, scale),
                Ok(Msg::Cancel { id }) => self.cancel(id),
                Ok(Msg::Reply(generation, frame)) => self.reply(generation, frame),
                Err(RecvTimeoutError::Timeout) => {
                    if waiting {
                        self.gone();
                    }
                }
            }
        }
        self.running = None;
    }

    fn emit(&self, event: Event) {
        let _ = self.events.try_send(event);
    }

    fn start(&mut self) {
        self.generation += 1;
        let generation = self.generation;
        let launched = match launch::launch(&self.helper) {
            Ok(launched) => launched,
            Err(_) => {
                self.die();
                return;
            }
        };
        let replies = self.replies.clone();
        let mut stdout = BufReader::new(launched.stdout);
        thread::Builder::new()
            .name("pdf-preview-read".into())
            .spawn(move || {
                loop {
                    match read_reply(&mut stdout) {
                        Ok(Some(frame)) => {
                            if replies.send(Msg::Reply(generation, Some(frame))).is_err() {
                                return;
                            }
                        }
                        _ => {
                            let _ = replies.send(Msg::Reply(generation, None));
                            return;
                        }
                    }
                }
            })
            .ok();
        self.progress = Instant::now();
        self.running = Some(Running {
            generation,
            phase: Phase::Ready,
            stdin: BufWriter::new(launched.stdin),
            handle: launched.handle,
        });
    }

    fn write(&mut self, request: &Request, payload: &[u8]) {
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if write_frame(&mut running.stdin, request, payload).is_err() {
            self.gone();
        }
    }

    fn die(&mut self) {
        self.dead = true;
        self.running = None;
        if !self.opened {
            self.emit(Event::Failed);
        }
        for id in std::mem::take(&mut self.pending).into_keys() {
            self.emit(Event::PageFailed { id });
        }
    }

    fn gone(&mut self) {
        let Some(running) = self.running.take() else {
            return;
        };
        let serving = running.phase == Phase::Serving;
        drop(running);
        if !serving {
            self.die();
            return;
        }
        if self.pending.is_empty() {
            return;
        }
        self.crashes += 1;
        if self.crashes >= MAX_CRASHES {
            self.die();
            return;
        }
        for id in std::mem::take(&mut self.pending).into_keys() {
            self.emit(Event::PageFailed { id });
        }
    }

    fn render(&mut self, id: u64, page: u32, scale: f32) {
        if self.dead {
            self.emit(Event::PageFailed { id });
            return;
        }
        if self.pending.is_empty() {
            self.progress = Instant::now();
        }
        self.pending.insert(id, (page, scale));
        match self.running.as_ref().map(|r| r.phase) {
            None => self.start(),
            Some(Phase::Serving) => self.write(&Request::Render { id, page, scale }, &[]),
            Some(_) => {}
        }
    }

    fn cancel(&mut self, id: u64) {
        if self.pending.remove(&id).is_some()
            && self
                .running
                .as_ref()
                .is_some_and(|r| r.phase == Phase::Serving)
        {
            self.write(&Request::Cancel { id }, &[]);
        }
    }

    fn reply(&mut self, generation: u64, frame: Option<(Reply, Vec<u8>)>) {
        let Some(phase) = self
            .running
            .as_ref()
            .filter(|r| r.generation == generation)
            .map(|r| r.phase)
        else {
            return;
        };
        self.progress = Instant::now();
        let Some((reply, payload)) = frame else {
            self.gone();
            return;
        };
        match (phase, reply) {
            (Phase::Ready, Reply::Ready { confined: true }) => {
                self.set_phase(Phase::Opening);
                let bytes = self.bytes.clone();
                let bytes = (*bytes).as_ref();
                match u32::try_from(bytes.len()) {
                    Ok(len) => self.write(&Request::Open { bytes: len }, bytes),
                    Err(_) => self.die(),
                }
            }
            (Phase::Opening, Reply::Opened { .. }) => match decode_sizes(&payload) {
                Some(sizes) if !sizes.is_empty() => {
                    self.set_phase(Phase::Serving);
                    if !self.opened {
                        self.opened = true;
                        self.emit(Event::Opened(sizes));
                    }
                    let queued: Vec<_> = self.pending.iter().map(|(k, v)| (*k, *v)).collect();
                    for (id, (page, scale)) in queued {
                        self.write(&Request::Render { id, page, scale }, &[]);
                    }
                }
                _ => self.die(),
            },
            (Phase::Opening, Reply::Password) => {
                self.dead = true;
                self.running = None;
                if !self.opened {
                    self.emit(Event::Password);
                }
            }
            (Phase::Serving, Reply::Page { id, width, height }) => {
                if self.pending.remove(&id).is_some() {
                    self.emit(Event::Page {
                        id,
                        width,
                        height,
                        bgra: payload,
                    });
                }
            }
            (Phase::Serving, Reply::PageFailed { id }) => {
                if self.pending.remove(&id).is_some() {
                    self.emit(Event::PageFailed { id });
                }
            }
            _ => self.die(),
        }
    }

    fn set_phase(&mut self, phase: Phase) {
        if let Some(running) = self.running.as_mut() {
            running.phase = phase;
        }
    }
}
