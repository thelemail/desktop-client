use std::future::Future;

use gpui_kit::{Context, Task};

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
