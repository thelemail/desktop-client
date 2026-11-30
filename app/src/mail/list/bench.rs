use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use thelemail_core::mailbox::row::{Direction, Sealed};
use thelemail_core::mailbox::{MailFolder, MailRow, StreamSnapshot};

pub const ROWS: usize = 100_000;
const SPEED: f32 = 3000.0;
const LEG: Duration = Duration::from_secs(6);
const MISSED: f32 = 1000.0 / 120.0 * 1.5;
const BUDGET: f32 = 1000.0 / 120.0;

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

pub fn allocations() -> u64 {
    ALLOCATIONS.load(Ordering::Relaxed)
}

const NAMES: [&str; 12] = [
    "Nora Calloway",
    "Ines Calloway",
    "Thelemail",
    "Billing",
    "Mara Okonkwo-Lindqvist",
    "Dev Patel",
    "A",
    "Grandma",
    "Support team at a very long organisation name",
    "Jules",
    "Camille Fontaine",
    "noreply@notifications.thelemail.test",
];

const SUBJECTS: [&str; 8] = [
    "Lunch?",
    "Quarterly numbers for the board, final draft attached",
    "Re: Re: Fwd: the flat viewing on Saturday",
    "Your receipt",
    "Invitation: planning sync @ Tue 8 Sept 10:00",
    "A very long subject line that keeps going well past the width of any sensible list pane",
    "Ok",
    "Weekly digest",
];

pub fn rows(now_ms: i64) -> Arc<Vec<MailRow>> {
    let rows = (0..ROWS)
        .map(|i| MailRow {
            id: format!("bench-{i:06}"),
            direction: Direction::Received,
            folder: MailFolder::INBOX,
            folder_id: None,
            returns_to_archive: false,
            from: NAMES[i % NAMES.len()].to_owned(),
            from_addr: format!("sender{}@thelemail.test", i % NAMES.len()),
            sender_mismatch: i % 97 == 0,
            bimi_domain: None,
            unsubscribe: None,
            calendar_method: (i % 31 == 0).then(|| "REQUEST".to_owned()),
            to: String::new(),
            recipients: Vec::new(),
            reply_to: None,
            epoch: now_ms - (i as i64) * 7 * 60 * 1000,
            subject: SUBJECTS[i % SUBJECTS.len()].to_owned(),
            snippet: SUBJECTS[(i + 3) % SUBJECTS.len()].repeat(2),
            labels: Vec::new(),
            label_counts: None,
            unread: i % 3 == 0,
            starred: i % 11 == 0,
            snoozed_until: None,
            thread_count: (i % 5 == 0).then_some(3),
            thread_root_id: None,
            attachment_count: if i % 7 == 0 { 2 } else { 0 },
            sent_by: None,
            trust_tier: None,
            sealed: Sealed::Open,
        })
        .collect();
    Arc::new(rows)
}

pub fn snapshot(rows: &Arc<Vec<MailRow>>) -> StreamSnapshot {
    StreamSnapshot {
        rows: rows.clone(),
        loaded: true,
        exhausted: true,
        ..StreamSnapshot::default()
    }
}

pub struct Bench {
    pub rows: Arc<Vec<MailRow>>,
    started: bool,
    leg: usize,
    leg_start: Option<Instant>,
    last: Option<Instant>,
    last_allocs: u64,
    work_now: f32,
    list_allocs_now: u64,
    frames: Vec<f32>,
    work: Vec<f32>,
    allocs: Vec<u64>,
    list_allocs: Vec<u64>,
    done: bool,
}

impl Bench {
    pub fn new(now_ms: i64) -> Self {
        Self {
            rows: rows(now_ms),
            started: false,
            leg: 0,
            leg_start: None,
            last: None,
            last_allocs: 0,
            work_now: 0.0,
            list_allocs_now: 0,
            frames: Vec::with_capacity(4096),
            work: Vec::with_capacity(4096),
            allocs: Vec::with_capacity(4096),
            list_allocs: Vec::with_capacity(4096),
            done: false,
        }
    }

    pub fn start(&mut self) -> bool {
        !std::mem::replace(&mut self.started, true)
    }

    pub fn add(&mut self, work_ms: f32, allocs: u64) {
        self.work_now += work_ms;
        self.list_allocs_now += allocs;
    }

    pub fn frame(&mut self, top: f32, height: f32) -> Option<f32> {
        if self.done {
            return None;
        }
        let now = Instant::now();
        let allocs = allocations();
        let start = *self.leg_start.get_or_insert(now);
        if let Some(last) = self.last
            && now.duration_since(start) > Duration::from_millis(500)
        {
            let dt = now.duration_since(last).as_secs_f32() * 1000.0;
            if dt > MISSED {
                tracing::info!(
                    "bench: miss {:.1} ms in leg {} at {:.0} ms, list work {:.3} ms",
                    dt,
                    self.leg,
                    now.duration_since(start).as_secs_f32() * 1000.0,
                    self.work_now
                );
            }
            self.frames.push(dt);
            self.work.push(self.work_now);
            self.allocs.push(allocs - self.last_allocs);
            self.list_allocs.push(self.list_allocs_now);
        }
        self.work_now = 0.0;
        self.list_allocs_now = 0;
        let dt = self
            .last
            .map(|l| now.duration_since(l).as_secs_f32())
            .unwrap_or(BUDGET / 1000.0)
            .min(4.0 * BUDGET / 1000.0);
        self.last = Some(now);
        self.last_allocs = allocs;
        if now.duration_since(start) >= LEG {
            self.leg += 1;
            self.leg_start = Some(now);
            self.last = None;
            return match self.leg {
                1 => Some(height * 0.5),
                2 => Some(height * 0.95 - 2.0 * SPEED * LEG.as_secs_f32()),
                _ => {
                    self.report();
                    self.done = true;
                    None
                }
            };
        }
        Some(top + SPEED * dt)
    }

    fn report(&self) {
        fn pct<T: Copy + PartialOrd + Default>(v: &[T], p: f32) -> T {
            let mut v = v.to_vec();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            v.get(((v.len().max(1) - 1) as f32 * p) as usize)
                .copied()
                .unwrap_or_default()
        }
        let missed = self.frames.iter().filter(|f| **f > MISSED).count();
        let over = self.frames.iter().filter(|f| **f > BUDGET + 0.5).count();
        tracing::info!(
            "bench: {} rows, {} frames, interval p50 {:.2} ms p99 {:.2} ms max {:.2} ms, over {:.1} ms {} missed (> {:.1} ms) {}, list work p50 {:.3} ms p99 {:.3} ms max {:.3} ms, allocations per frame p50 {} p99 {} max {}, list allocations per frame p50 {} p99 {} max {}",
            ROWS,
            self.frames.len(),
            pct(&self.frames, 0.5),
            pct(&self.frames, 0.99),
            pct(&self.frames, 1.0),
            BUDGET + 0.5,
            over,
            MISSED,
            missed,
            pct(&self.work, 0.5),
            pct(&self.work, 0.99),
            pct(&self.work, 1.0),
            pct(&self.allocs, 0.5),
            pct(&self.allocs, 0.99),
            pct(&self.allocs, 1.0),
            pct(&self.list_allocs, 0.5),
            pct(&self.list_allocs, 0.99),
            pct(&self.list_allocs, 1.0),
        );
    }
}
