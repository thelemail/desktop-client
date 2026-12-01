use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use async_channel::{Receiver, Sender};
use thelemail_render::Theme;

use crate::document::{BodyDocument, FindMatch, OutlineNode, Tile, warm_fonts};
use crate::net::NetRequest;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metrics {
    pub width: f32,
    pub height: f32,
    pub zoom: f32,
    pub natural_width: f32,
    pub theme: Theme,
    pub designed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SelectOp {
    From(f32, f32),
    To(f32, f32),
    Word(f32, f32),
    All,
    Clear,
}

type Reply<T> = Sender<T>;

enum Job {
    Open {
        id: u64,
        src_doc: String,
        theme: Theme,
        width: f32,
        scale: f32,
        reply: Reply<Metrics>,
    },
    Close(u64),
    Width(u64, f32, Reply<Option<Metrics>>),
    Theme(u64, Theme, Reply<Option<Metrics>>),
    Paint {
        id: u64,
        top: f32,
        height: f32,
        scale: f32,
        reply: Reply<Option<Tile>>,
    },
    LinkAt(u64, f32, f32, Reply<Option<String>>),
    TextAt(u64, f32, f32, Reply<bool>),
    Select(u64, SelectOp, Reply<bool>),
    Selected(u64, Reply<Option<String>>),
    Find(u64, String, Reply<Vec<FindMatch>>),
    Outline(u64, Reply<Vec<OutlineNode>>),
    Net(u64, Reply<Vec<NetRequest>>),
}

fn metrics(doc: &BodyDocument) -> Metrics {
    Metrics {
        width: doc.width(),
        height: doc.height(),
        zoom: doc.zoom(),
        natural_width: doc.natural_width(),
        theme: doc.theme(),
        designed: doc.designed(),
    }
}

fn run(jobs: Receiver<Job>) {
    warm_fonts();
    let mut docs: HashMap<u64, BodyDocument> = HashMap::new();
    while let Ok(job) = jobs.recv_blocking() {
        match job {
            Job::Open {
                id,
                src_doc,
                theme,
                width,
                scale,
                reply,
            } => {
                let doc = BodyDocument::new(&src_doc, theme, width, scale);
                let _ = reply.try_send(metrics(&doc));
                docs.insert(id, doc);
            }
            Job::Close(id) => {
                docs.remove(&id);
            }
            Job::Width(id, width, reply) => {
                let out = docs.get_mut(&id).map(|doc| {
                    if (doc.width() - width).abs() >= 0.5 {
                        doc.set_width(width);
                    }
                    metrics(doc)
                });
                let _ = reply.try_send(out);
            }
            Job::Theme(id, theme, reply) => {
                let out = docs.get_mut(&id).map(|doc| {
                    doc.set_theme(theme);
                    metrics(doc)
                });
                let _ = reply.try_send(out);
            }
            Job::Paint {
                id,
                top,
                height,
                scale,
                reply,
            } => {
                if reply.is_closed() {
                    continue;
                }
                let out = docs
                    .get_mut(&id)
                    .map(|doc| doc.paint_tile(top, height, scale));
                let _ = reply.try_send(out);
            }
            Job::LinkAt(id, x, y, reply) => {
                let _ = reply.try_send(docs.get(&id).and_then(|doc| doc.link_at(x, y)));
            }
            Job::TextAt(id, x, y, reply) => {
                let _ = reply.try_send(docs.get(&id).is_some_and(|doc| doc.text_at(x, y)));
            }
            Job::Select(id, op, reply) => {
                let changed = docs.get_mut(&id).is_some_and(|doc| match op {
                    SelectOp::From(x, y) => doc.select_from(x, y),
                    SelectOp::To(x, y) => doc.select_to(x, y),
                    SelectOp::Word(x, y) => doc.select_word(x, y),
                    SelectOp::All => {
                        doc.select_all();
                        true
                    }
                    SelectOp::Clear => {
                        let had = doc.has_selection();
                        doc.clear_selection();
                        had
                    }
                });
                let _ = reply.try_send(changed);
            }
            Job::Selected(id, reply) => {
                let _ = reply.try_send(docs.get(&id).and_then(BodyDocument::selected_text));
            }
            Job::Find(id, query, reply) => {
                let _ = reply.try_send(
                    docs.get(&id)
                        .map(|doc| doc.find(&query))
                        .unwrap_or_default(),
                );
            }
            Job::Outline(id, reply) => {
                let _ =
                    reply.try_send(docs.get(&id).map(BodyDocument::outline).unwrap_or_default());
            }
            Job::Net(id, reply) => {
                let _ = reply.try_send(
                    docs.get(&id)
                        .map(|doc| doc.net().requests())
                        .unwrap_or_default(),
                );
            }
        }
    }
}

struct Engine {
    jobs: Sender<Job>,
    next: AtomicU64,
}

static ENGINE: LazyLock<Engine> = LazyLock::new(|| {
    let (jobs, rx) = async_channel::unbounded();
    let spawned = std::thread::Builder::new()
        .name("thelemail-body".to_owned())
        .spawn(move || run(rx));
    if spawned.is_err() {
        jobs.close();
    }
    Engine {
        jobs,
        next: AtomicU64::new(1),
    }
});

pub fn start() {
    LazyLock::force(&ENGINE);
}

struct Handle {
    id: u64,
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = ENGINE.jobs.try_send(Job::Close(self.id));
    }
}

#[derive(Clone)]
pub struct Body {
    handle: Arc<Handle>,
}

fn ask<T: Send + 'static>(
    build: impl FnOnce(Reply<T>) -> Job,
) -> impl Future<Output = Option<T>> + 'static {
    let (reply, answer) = async_channel::bounded(1);
    let sent = ENGINE.jobs.try_send(build(reply)).is_ok();
    async move {
        if !sent {
            return None;
        }
        answer.recv().await.ok()
    }
}

impl Body {
    pub fn open(
        src_doc: String,
        theme: Theme,
        width: f32,
        scale: f32,
    ) -> impl Future<Output = Option<(Body, Metrics)>> + 'static {
        let id = ENGINE.next.fetch_add(1, Ordering::Relaxed);
        let body = Body {
            handle: Arc::new(Handle { id }),
        };
        let answer = ask(move |reply| Job::Open {
            id,
            src_doc,
            theme,
            width,
            scale,
            reply,
        });
        async move { answer.await.map(|metrics| (body, metrics)) }
    }

    fn id(&self) -> u64 {
        self.handle.id
    }

    pub fn set_width(&self, width: f32) -> impl Future<Output = Option<Metrics>> + 'static {
        let id = self.id();
        let keep = self.clone();
        let answer = ask(move |reply| Job::Width(id, width, reply));
        async move {
            let out = answer.await.flatten();
            drop(keep);
            out
        }
    }

    pub fn set_theme(&self, theme: Theme) -> impl Future<Output = Option<Metrics>> + 'static {
        let id = self.id();
        let keep = self.clone();
        let answer = ask(move |reply| Job::Theme(id, theme, reply));
        async move {
            let out = answer.await.flatten();
            drop(keep);
            out
        }
    }

    pub fn paint(
        &self,
        top: f32,
        height: f32,
        scale: f32,
    ) -> impl Future<Output = Option<Tile>> + 'static {
        let id = self.id();
        let keep = self.clone();
        let answer = ask(move |reply| Job::Paint {
            id,
            top,
            height,
            scale,
            reply,
        });
        async move {
            let out = answer.await.flatten();
            drop(keep);
            out
        }
    }

    pub fn link_at(&self, x: f32, y: f32) -> impl Future<Output = Option<String>> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::LinkAt(id, x, y, reply));
        async move { answer.await.flatten() }
    }

    pub fn text_at(&self, x: f32, y: f32) -> impl Future<Output = bool> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::TextAt(id, x, y, reply));
        async move { answer.await.unwrap_or(false) }
    }

    pub fn select(&self, op: SelectOp) -> impl Future<Output = bool> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::Select(id, op, reply));
        async move { answer.await.unwrap_or(false) }
    }

    pub fn selected_text(&self) -> impl Future<Output = Option<String>> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::Selected(id, reply));
        async move { answer.await.flatten() }
    }

    pub fn find(&self, query: String) -> impl Future<Output = Vec<FindMatch>> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::Find(id, query, reply));
        async move { answer.await.unwrap_or_default() }
    }

    pub fn outline(&self) -> impl Future<Output = Vec<OutlineNode>> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::Outline(id, reply));
        async move { answer.await.unwrap_or_default() }
    }

    pub fn net(&self) -> impl Future<Output = Vec<NetRequest>> + 'static {
        let id = self.id();
        let answer = ask(move |reply| Job::Net(id, reply));
        async move { answer.await.unwrap_or_default() }
    }
}

impl PartialEq for Body {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Body").field(&self.id()).finish()
    }
}
