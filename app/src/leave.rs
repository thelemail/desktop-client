use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, Global, IntoElement, ParentElement,
    Styled, Subscription, Task, Text, div,
};
use thelemail_i18n::m;
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::theme::Theme;

#[cfg_attr(not(debug_assertions), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Sending,
    Uploading,
    DraftUnsaved,
    ReplyUnsaved,
}

impl Reason {
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub const ALL: [Self; 4] = [
        Self::Sending,
        Self::Uploading,
        Self::DraftUnsaved,
        Self::ReplyUnsaved,
    ];

    fn text(self) -> &'static str {
        match self {
            Self::Sending => m::mail_compose_hold_sending(),
            Self::Uploading => m::mail_compose_hold_uploading(),
            Self::DraftUnsaved => m::mail_compose_hold_draft_unsaved(),
            Self::ReplyUnsaved => m::mail_compose_hold_reply_unsaved(),
        }
    }
}

type Check = Box<dyn Fn(&App) -> bool>;
type Settle = Box<dyn Fn(&mut App) -> Task<bool>>;
type Why = Box<dyn Fn(&App) -> Reason>;
type Focus = Box<dyn Fn(&mut App)>;

pub struct Guard {
    pub pending: Check,
    pub settle: Settle,
    pub reason: Why,
    pub focus: Option<Focus>,
}

type Guards = Rc<RefCell<Vec<(u64, Rc<Guard>)>>>;
type Proceed = Box<dyn FnOnce(&mut App)>;

struct Prompt {
    reasons: Vec<Reason>,
    blocked: Vec<Rc<Guard>>,
    proceed: Proceed,
}

pub struct Leave {
    guards: Guards,
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    next: u64,
    settling: bool,
    prompt: Option<Prompt>,
}

#[derive(Clone)]
pub struct LeaveHandle(pub Entity<Leave>);

impl Global for LeaveHandle {}

pub fn init(cx: &mut App) -> Entity<Leave> {
    let leave = cx.new(|_| Leave {
        guards: Rc::default(),
        next: 0,
        settling: false,
        prompt: None,
    });
    cx.set_global(LeaveHandle(leave.clone()));
    leave
}

fn handle(cx: &App) -> Entity<Leave> {
    cx.global::<LeaveHandle>().0.clone()
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub fn hold(guard: Guard, cx: &mut App) -> Subscription {
    let leave = handle(cx);
    let guards = leave.update(cx, |leave, _| {
        leave.next += 1;
        leave.guards.borrow_mut().push((leave.next, Rc::new(guard)));
        (leave.guards.clone(), leave.next)
    });
    let (guards, id) = guards;
    Subscription::new(move || guards.borrow_mut().retain(|(g, _)| *g != id))
}

fn pending_guards(cx: &App) -> Vec<Rc<Guard>> {
    let leave = handle(cx);
    let guards = leave.read(cx).guards.borrow().clone();
    guards
        .into_iter()
        .map(|(_, guard)| guard)
        .filter(|guard| (guard.pending)(cx))
        .collect()
}

pub fn pending(cx: &App) -> bool {
    !pending_guards(cx).is_empty()
}

pub fn blocked(results: &[bool]) -> Vec<usize> {
    results
        .iter()
        .enumerate()
        .filter(|(_, ok)| !**ok)
        .map(|(ix, _)| ix)
        .collect()
}

pub fn request(cx: &mut App, proceed: impl FnOnce(&mut App) + 'static) {
    let guards = pending_guards(cx);
    if guards.is_empty() {
        cx.defer(proceed);
        return;
    }
    let leave = handle(cx);
    if leave.read(cx).settling || leave.read(cx).prompt.is_some() {
        return;
    }
    leave.update(cx, |leave, cx| {
        leave.settling = true;
        cx.notify();
    });
    let tasks: Vec<Task<bool>> = guards.iter().map(|g| (g.settle)(cx)).collect();
    cx.spawn(async move |cx| {
        let mut results = Vec::with_capacity(tasks.len());
        for task in tasks {
            results.push(task.await);
        }
        cx.update(|cx| {
            let stuck = blocked(&results);
            let still: Vec<Rc<Guard>> = stuck
                .into_iter()
                .map(|ix| guards[ix].clone())
                .filter(|guard| (guard.pending)(cx))
                .collect();
            if still.is_empty() {
                leave.update(cx, |leave, cx| {
                    leave.settling = false;
                    cx.notify();
                });
                proceed(cx);
                return;
            }
            let mut reasons: Vec<Reason> = still.iter().map(|g| (g.reason)(cx)).collect();
            reasons.dedup();
            leave.update(cx, |leave, cx| {
                leave.settling = false;
                leave.prompt = Some(Prompt {
                    reasons,
                    blocked: still,
                    proceed: Box::new(proceed),
                });
                cx.notify();
            });
        });
    })
    .detach();
}

pub fn quit(cx: &mut App) {
    request(cx, |cx| cx.quit());
}

impl Leave {
    fn stay(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        cx.notify();
        if let Some(guard) = prompt.blocked.first().cloned() {
            cx.defer(move |cx| {
                if let Some(focus) = guard.focus.as_ref() {
                    focus(cx);
                }
            });
        }
    }

    fn go(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        cx.notify();
        cx.defer(prompt.proceed);
    }
}

pub fn render(leave: &Entity<Leave>, theme: Theme, cx: &App) -> AnyElement {
    let reasons = leave
        .read(cx)
        .prompt
        .as_ref()
        .map(|p| p.reasons.clone())
        .unwrap_or_default();
    let open = !reasons.is_empty();
    let stay = leave.downgrade();
    let close = leave.downgrade();
    let go = leave.downgrade();
    ConfirmDialog::new(
        "leave-guard",
        m::mail_compose_unsaved(),
        m::desktop_leave_anyway(),
    )
    .open(open)
    .danger()
    .cancel_label(m::desktop_leave_stay())
    .theme(theme)
    .child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .children(reasons.into_iter().enumerate().map(|(i, r)| {
                div().child(Text::new(
                    ElementId::Name(format!("reason-{i}").into()),
                    r.text().into(),
                ))
            })),
    )
    .on_cancel(move |_, cx| {
        stay.update(cx, |leave, cx| leave.stay(cx)).ok();
    })
    .on_close(move |_, cx| {
        close.update(cx, |leave, cx| leave.stay(cx)).ok();
    })
    .on_confirm(move |_, cx| {
        go.update(cx, |leave, cx| leave.go(cx)).ok();
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_guards_that_failed_to_settle_block_leaving() {
        assert_eq!(blocked(&[true, false, true, false]), [1, 3]);
        assert!(blocked(&[true, true]).is_empty());
        assert!(blocked(&[]).is_empty());
    }
}
