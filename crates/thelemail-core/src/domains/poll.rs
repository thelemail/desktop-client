use std::time::{Duration, Instant};

pub const LIST_EVERY: Duration = Duration::from_secs(60);
pub const CHECK_EVERY: Duration = Duration::from_secs(30);
pub const CLOCK_EVERY: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct Poller {
    every: Duration,
    due: Option<Instant>,
    busy: bool,
    stopped: bool,
}

impl Poller {
    pub fn start(every: Duration, now: Instant, visible: bool) -> Self {
        Self {
            every,
            due: visible.then(|| now + every),
            busy: false,
            stopped: false,
        }
    }

    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub fn fire(&mut self, now: Instant) -> bool {
        if self.stopped || self.busy || !self.due.is_some_and(|d| now >= d) {
            return false;
        }
        self.busy = true;
        self.due = None;
        true
    }

    pub fn finished(&mut self, now: Instant, visible: bool) {
        self.busy = false;
        self.due = (!self.stopped && visible).then(|| now + self.every);
    }

    pub fn shown(&mut self) -> bool {
        if self.stopped || self.busy {
            return false;
        }
        self.busy = true;
        self.due = None;
        true
    }

    pub fn hidden(&mut self) {
        self.due = None;
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        self.due = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Clock {
        start: Instant,
        poller: Poller,
        visible: bool,
        runs: Vec<u64>,
        pending: Option<u64>,
    }

    impl Clock {
        fn new(visible: bool) -> Self {
            let start = Instant::now();
            Self {
                start,
                poller: Poller::start(CHECK_EVERY, start, visible),
                visible,
                runs: Vec::new(),
                pending: None,
            }
        }

        fn at(&self, secs: u64) -> Instant {
            self.start + Duration::from_secs(secs)
        }

        fn advance_to(&mut self, secs: u64, run_takes: u64) {
            for s in 0..=secs {
                if self.pending == Some(s) {
                    self.pending = None;
                    self.poller.finished(self.at(s), self.visible);
                }
                if self.poller.fire(self.at(s)) {
                    self.runs.push(s);
                    if run_takes == 0 {
                        self.poller.finished(self.at(s), self.visible);
                    } else {
                        self.pending = Some(s + run_takes);
                    }
                }
            }
        }

        fn set_visible(&mut self, secs: u64, visible: bool) {
            self.visible = visible;
            if visible {
                if self.poller.shown() {
                    self.runs.push(secs);
                    self.pending = Some(secs);
                    self.poller.finished(self.at(secs), true);
                    self.pending = None;
                }
            } else {
                self.poller.hidden();
            }
        }
    }

    #[test]
    fn runs_after_each_interval_and_not_at_once() {
        let mut c = Clock::new(true);
        c.advance_to(29, 0);
        assert!(c.runs.is_empty());
        c.advance_to(60, 0);
        assert_eq!(c.runs, [30, 60]);
    }

    #[test]
    fn pauses_while_hidden_and_runs_at_once_when_shown() {
        let mut c = Clock::new(true);
        c.set_visible(0, false);
        c.advance_to(90, 0);
        assert!(c.runs.is_empty());
        c.set_visible(90, true);
        assert_eq!(c.runs, [90]);
        let mut later = Vec::new();
        for s in 91..=150 {
            if c.poller.fire(c.at(s)) {
                later.push(s);
                c.poller.finished(c.at(s), true);
            }
        }
        assert_eq!(later, [120, 150]);
    }

    #[test]
    fn never_overlaps_a_run_still_in_flight() {
        let mut c = Clock::new(true);
        c.advance_to(31, 45);
        assert_eq!(c.runs, [30]);
        assert!(!c.poller.shown());
        c.advance_to(140, 45);
        assert_eq!(c.runs, [30, 105]);
    }

    #[test]
    fn a_run_ending_while_hidden_schedules_nothing_until_shown() {
        let mut p = Poller::start(CHECK_EVERY, Instant::now(), true);
        let due = p.due().expect("due");
        assert!(p.fire(due));
        p.hidden();
        p.finished(due + Duration::from_secs(1), false);
        assert_eq!(p.due(), None);
        assert!(p.shown());
    }

    #[test]
    fn keeps_polling_after_a_failed_run() {
        let mut c = Clock::new(true);
        c.advance_to(90, 0);
        assert_eq!(c.runs, [30, 60, 90]);
    }

    #[test]
    fn stops_for_good() {
        let now = Instant::now();
        let mut p = Poller::start(CHECK_EVERY, now, true);
        p.stop();
        assert!(p.is_stopped());
        assert!(!p.fire(now + Duration::from_secs(600)));
        assert!(!p.shown());
        p.finished(now, true);
        assert_eq!(p.due(), None);
    }

    #[test]
    fn a_hidden_start_waits_to_be_shown() {
        let now = Instant::now();
        let mut p = Poller::start(LIST_EVERY, now, false);
        assert_eq!(p.due(), None);
        assert!(!p.fire(now + Duration::from_secs(600)));
        assert!(p.shown());
    }
}
