use std::future::Future;

use gpui_kit::{Context, Task, Window};

use crate::services::Services;

pub fn run<E: 'static, T: Send + 'static>(
    cx: &mut Context<E>,
    work: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut E, T, &mut Context<E>) + 'static,
) -> Task<()> {
    let handle = cx.global::<Services>().runtime().spawn(work);
    cx.spawn(async move |this, cx| {
        let Ok(value) = handle.await else {
            return;
        };
        let _ = this.update(cx, |this, cx| done(this, value, cx));
    })
}

pub fn run_in<E: 'static, T: Send + 'static>(
    window: &mut Window,
    cx: &mut Context<E>,
    work: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(&mut E, T, &mut Window, &mut Context<E>) + 'static,
) -> Task<()> {
    let handle = cx.global::<Services>().runtime().spawn(work);
    cx.spawn_in(window, async move |this, cx| {
        let Ok(value) = handle.await else {
            return;
        };
        let _ = this.update_in(cx, |this, window, cx| done(this, value, window, cx));
    })
}
