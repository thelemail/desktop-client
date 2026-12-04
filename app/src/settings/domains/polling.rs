use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::{Context, Subscription, Task, Window};
use thelemail_core::domains::poll::{CLOCK_EVERY, Poller};

use crate::services::Services;

const IDLE: Duration = Duration::from_secs(1);

pub type Run = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>>>;

pub struct Polling {
    poller: Rc<RefCell<Poller>>,
    _loop: Task<()>,
    _visibility: Subscription,
}

impl Drop for Polling {
    fn drop(&mut self) {
        self.poller.borrow_mut().stop();
    }
}

fn execute<E: 'static>(
    poller: Rc<RefCell<Poller>>,
    visible: Rc<Cell<bool>>,
    run: Run,
    cx: &mut Context<E>,
) {
    let handle = cx.global::<Services>().runtime().spawn(run());
    cx.spawn(async move |_, _| {
        let _ = handle.await;
        poller.borrow_mut().finished(Instant::now(), visible.get());
    })
    .detach();
}

impl Polling {
    pub fn start<E: 'static>(
        every: Duration,
        run: Run,
        window: &mut Window,
        cx: &mut Context<E>,
    ) -> Self {
        let visible = Rc::new(Cell::new(window.is_visible()));
        let poller = Rc::new(RefCell::new(Poller::start(
            every,
            Instant::now(),
            visible.get(),
        )));
        let visibility = {
            let poller = poller.clone();
            let visible = visible.clone();
            let run = run.clone();
            cx.observe_window_visibility(window, move |_, _, window, cx| {
                let shown = window.is_visible();
                if shown == visible.get() {
                    return;
                }
                visible.set(shown);
                if !shown {
                    poller.borrow_mut().hidden();
                } else if poller.borrow_mut().shown() {
                    execute(poller.clone(), visible.clone(), run.clone(), cx);
                }
            })
        };
        let task = {
            let poller = poller.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let wait = poller
                        .borrow()
                        .due()
                        .map_or(IDLE, |d| d.saturating_duration_since(Instant::now()))
                        .min(every);
                    cx.background_executor().timer(wait).await;
                    if poller.borrow().is_stopped() {
                        return;
                    }
                    if !poller.borrow_mut().fire(Instant::now()) {
                        continue;
                    }
                    let poller = poller.clone();
                    let visible = visible.clone();
                    let run = run.clone();
                    if this
                        .update(cx, |_, cx| execute(poller, visible, run, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            })
        };
        Self {
            poller,
            _loop: task,
            _visibility: visibility,
        }
    }
}

pub fn clock<E: 'static>(cx: &mut Context<E>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(CLOCK_EVERY).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                return;
            }
        }
    })
}
