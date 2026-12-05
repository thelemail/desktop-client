use std::sync::Arc;
use std::time::Duration;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use thelemail_core::paths;
use thelemail_core::updates::{self, Notice, UpdateError, Updater};
use thelemail_i18n::m;
use thelemail_ui::icons::IconName;
use thelemail_ui::strip::{Strip, StripTone};
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::services::Services;

const FIRST_CHECK: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(10 * 60);
const NOTES_HEIGHT: f32 = 180.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Checking,
    Installing,
    Failed(&'static str),
}

pub struct UpdateState {
    updater: Arc<Updater>,
    phase: Phase,
    notes_open: bool,
    cant_check: bool,
}

impl Global for UpdateState {}

pub fn init(cx: &mut App) {
    let updater = Arc::new(Updater::new(&paths::data_root()));
    cx.set_global(UpdateState {
        updater: updater.clone(),
        phase: Phase::Idle,
        notes_open: false,
        cant_check: false,
    });
    let runtime = cx.global::<Services>().runtime().clone();
    runtime.spawn_blocking(updates::sweep);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_CHECK).await;
        let mut launched = true;
        loop {
            let updates = updater.updates();
            let due = if launched {
                !updates.installing()
            } else {
                updates.due()
            };
            launched = false;
            if due {
                cx.update(|cx| check(false, cx));
            }
            cx.background_executor().timer(TICK).await;
        }
    })
    .detach();
}

pub fn check_now(cx: &mut App) {
    check(true, cx);
}

fn check(manual: bool, cx: &mut App) {
    let Some(state) = cx.try_global::<UpdateState>() else {
        return;
    };
    if matches!(state.phase, Phase::Checking | Phase::Installing)
        || state.updater.updates().installing()
    {
        return;
    }
    let updater = state.updater.clone();
    if manual || state.phase == Phase::Idle {
        set(cx, |s| s.phase = Phase::Checking);
    }
    let (tx, rx) = async_channel::bounded(1);
    cx.global::<Services>().runtime().spawn(async move {
        let _ = tx.send(updater.check().await).await;
    });
    cx.spawn(async move |cx| {
        let notice = rx.recv().await.ok().flatten();
        cx.update(|cx| checked(notice, cx));
    })
    .detach();
}

pub struct Snapshot {
    pub status: updates::Status,
    pub phase: Phase,
    pub notes_open: bool,
}

pub fn snapshot(cx: &App) -> Option<Snapshot> {
    let state = cx.try_global::<UpdateState>()?;
    let updates = state.updater.updates();
    let phase = match state.phase {
        Phase::Installing if !updates.installing() => Phase::Idle,
        phase => phase,
    };
    Some(Snapshot {
        status: updates.status(),
        phase,
        notes_open: state.notes_open,
    })
}

pub fn toggle_notes(cx: &mut App) {
    set(cx, |s| s.notes_open = !s.notes_open);
}

fn checked(notice: Option<Notice>, cx: &mut App) {
    set(cx, |s| {
        if s.phase == Phase::Checking {
            s.phase = Phase::Idle;
        }
        let refused = s.updater.updates().status().manifest_refused.is_some();
        s.cant_check = notice.is_some() || (s.cant_check && refused);
    });
}

fn set(cx: &mut App, f: impl FnOnce(&mut UpdateState)) {
    f(cx.global_mut::<UpdateState>());
    cx.refresh_windows();
}

pub fn install(version: String, cx: &mut App) {
    let updater = cx.global::<UpdateState>().updater.clone();
    set(cx, |s| s.phase = Phase::Installing);
    let runtime = cx.global::<Services>().runtime().clone();
    let (tx, rx) = async_channel::bounded(1);
    let installing = updater.clone();
    runtime.spawn(async move {
        let _ = tx.send(installing.install(&version).await).await;
    });
    cx.spawn(async move |cx| {
        let Ok(result) = rx.recv().await else {
            return;
        };
        cx.update(|cx| match result {
            Ok(staged) => restart(
                Pending {
                    staged: Some(staged),
                    updater,
                },
                cx,
            ),
            Err(err) => failed(&err, cx),
        });
    })
    .detach();
}

struct Pending {
    staged: Option<updates::platform::Staged>,
    updater: Arc<Updater>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.staged.take().is_some() {
            self.updater.updates().abandon();
        }
    }
}

fn restart(pending: Pending, cx: &mut App) {
    let runtime = cx.global::<Services>().runtime().clone();
    crate::leave::request(cx, move |cx| {
        let mut pending = pending;
        let Some(staged) = pending.staged.take() else {
            return;
        };
        let updater = pending.updater.clone();
        let (tx, rx) = async_channel::bounded(1);
        runtime.spawn_blocking(move || {
            let _ = tx.send_blocking(updater.complete(staged));
        });
        cx.spawn(async move |cx| {
            let Ok(result) = rx.recv().await else {
                return;
            };
            cx.update(|cx| match result {
                Ok(()) => cx.quit(),
                Err(err) => failed(&err, cx),
            });
        })
        .detach();
    });
}

fn failed(err: &UpdateError, cx: &mut App) {
    set(cx, |s| s.phase = Phase::Failed(err.code));
}

pub fn problem(code: &str) -> &'static str {
    match code {
        "verify" => m::store_update_problem_verify(),
        "download" => m::store_update_problem_download(),
        "install" => m::store_update_problem_install(),
        "translocated" => m::store_update_problem_translocated(),
        "read-only" => m::store_update_problem_read_only(),
        "other-volume" => m::desktop_update_other_volume(),
        "unbundled" => m::store_update_problem_unbundled(),
        "stale" => m::store_update_problem_stale(),
        "busy" => m::store_update_problem_busy(),
        _ => m::store_update_problem_generic(),
    }
}

pub fn render(theme: Theme, cx: &App) -> Vec<AnyElement> {
    let Some(state) = cx.try_global::<UpdateState>() else {
        return Vec::new();
    };
    let Some(Snapshot { status, phase, .. }) = snapshot(cx) else {
        return Vec::new();
    };
    let release_page = |_: &_, _: &mut _, _: &mut App| crate::mail::open_latest_release();
    let strip = match phase {
        Phase::Installing => Some(Strip::new(
            "mail-update-progress",
            StripTone::Muted,
            IconName::ArrowsRotate,
            m::settings_about_installing(),
        )),
        Phase::Failed(code) => Some(
            Strip::new(
                "mail-update-failed",
                StripTone::Warn,
                IconName::ArrowsRotate,
                problem(code),
            )
            .action(m::desktop_update_download(), release_page)
            .dismiss(m::mail_update_later(), |_, _, cx| {
                set(cx, |s| s.phase = Phase::Idle)
            }),
        ),
        Phase::Idle | Phase::Checking => {
            match status.available.as_ref().filter(|_| !status.snoozed) {
                Some(available) => Some(offer(available, status.blocked, release_page)),
                None => (state.cant_check || status.check_stalled).then(|| {
                    Strip::new(
                        "mail-update-unchecked",
                        StripTone::Muted,
                        IconName::ArrowsRotate,
                        m::desktop_update_cant_check(),
                    )
                    .action(m::desktop_update_download(), release_page)
                    .dismiss(m::mail_update_later(), |_, _, cx| {
                        set(cx, |s| s.cant_check = false)
                    })
                }),
            }
        }
    };
    let notes = (phase != Phase::Installing && state.notes_open && !status.snoozed)
        .then(|| status.available.and_then(|a| a.notes))
        .flatten();
    strip
        .map(|strip| strip.theme(theme).into_any_element())
        .into_iter()
        .chain(notes.map(|notes| notes_panel(notes, theme)))
        .collect()
}

fn offer(
    available: &updates::Available,
    blocked: Option<&'static str>,
    release_page: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut App) + 'static,
) -> Strip {
    let text = match blocked {
        Some(code) => format!(
            "{} {}",
            m::mail_update_available(&available.version),
            problem(code)
        ),
        None => m::mail_update_available(&available.version),
    };
    let snooze = available.version.clone();
    let strip = Strip::new("mail-update", StripTone::Pine, IconName::ArrowsRotate, text)
        .when(available.notes.is_some(), |strip| {
            strip.secondary(m::mail_update_release_notes(), |_, _, cx| {
                set(cx, |s| s.notes_open = !s.notes_open)
            })
        })
        .dismiss(m::mail_update_later(), move |_, _, cx| {
            let snooze = snooze.clone();
            set(cx, move |s| {
                s.updater.updates().snooze(&snooze);
                s.notes_open = false;
            })
        });
    match blocked {
        Some(_) => strip.action(m::desktop_update_download(), release_page),
        None => {
            let version = available.version.clone();
            strip.action(m::desktop_update_restart(), move |_, _, cx| {
                install(version.clone(), cx)
            })
        }
    }
}

pub fn notes_panel(notes: String, theme: Theme) -> AnyElement {
    div()
        .id("mail-update-notes")
        .w_full()
        .flex_none()
        .max_h(px(NOTES_HEIGHT))
        .overflow_y_scroll()
        .px(px(18.0))
        .py(px(10.0))
        .bg(theme.color(ColorToken::BgSunken))
        .border_b_1()
        .border_color(theme.color(ColorToken::BorderSoft))
        .font_family(FONT_SANS.name)
        .text_size(px(12.5 * FONT_SANS.size_adjust))
        .line_height(relative(1.45))
        .text_color(theme.color(ColorToken::FgMuted))
        .whitespace_normal()
        .child(SharedString::from(notes))
        .into_any_element()
}
