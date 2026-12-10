use std::sync::Arc;
use std::time::Duration;
use thelemail_ui::zoom::px;

use gpui_kit::{
    AnyElement, App, Global, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Text, div, relative,
};
use thelemail_core::paths;
use thelemail_core::updates::{self, Notice, Progress, UpdateError, Updater};
use thelemail_i18n::m;
use thelemail_ui::alert::{Alert, AlertTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};

use crate::mail::banners::Banner;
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
    progress: Option<Progress>,
    restarting: bool,
    notes_open: bool,
    cant_check: bool,
}

impl Global for UpdateState {}

pub fn init(cx: &mut App) {
    let updater = Arc::new(Updater::new(&paths::data_root()));
    cx.set_global(UpdateState {
        updater: updater.clone(),
        phase: Phase::Idle,
        progress: None,
        restarting: false,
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
    let installing = state.updater.updates().installing();
    if state.phase == Phase::Checking || installing {
        return;
    }
    let updater = state.updater.clone();
    if manual || matches!(state.phase, Phase::Idle | Phase::Installing) {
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
    pub progress: Option<Progress>,
    pub restarting: bool,
    pub notes_open: bool,
}

pub fn snapshot(cx: &App) -> Option<Snapshot> {
    let state = cx.try_global::<UpdateState>()?;
    let updates = state.updater.updates();
    let phase = match state.phase {
        Phase::Installing if !updates.installing() => Phase::Idle,
        phase => phase,
    };
    let installing = phase == Phase::Installing;
    Some(Snapshot {
        status: updates.status(),
        phase,
        progress: state.progress.filter(|_| installing),
        restarting: state.restarting && installing,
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
    set(cx, |s| {
        s.phase = Phase::Installing;
        s.progress = None;
        s.restarting = false;
        s.notes_open = false;
    });
    let runtime = cx.global::<Services>().runtime().clone();
    let (tx, rx) = async_channel::bounded(1);
    let (progress_tx, progress_rx) = async_channel::unbounded();
    let installing = updater.clone();
    runtime.spawn(async move {
        let report = move |p: Progress| {
            let _ = progress_tx.try_send(p);
        };
        let _ = tx.send(installing.install(&version, &report).await).await;
    });
    cx.spawn(async move |cx| {
        while let Ok(progress) = progress_rx.recv().await {
            cx.update(|cx| {
                set(cx, |s| {
                    if s.phase == Phase::Installing && !s.restarting {
                        s.progress = Some(progress);
                    }
                })
            });
        }
    })
    .detach();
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
        set(cx, |s| s.restarting = true);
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
    set(cx, |s| {
        s.phase = Phase::Failed(err.code);
        s.progress = None;
        s.restarting = false;
    });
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

pub fn banners(cx: &App) -> Vec<Banner> {
    let Some(state) = cx.try_global::<UpdateState>() else {
        return Vec::new();
    };
    let Some(snap) = snapshot(cx) else {
        return Vec::new();
    };
    let status = snap.status;
    let offered = status.available.clone().filter(|_| !status.snoozed);
    let mut out = Vec::new();
    match snap.phase {
        Phase::Installing => {
            let available = status.available.clone();
            let detail = progress_text(snap.progress, snap.restarting);
            out.push(Banner::new("update", move |theme| {
                Alert::new(
                    "mail-update",
                    AlertTone::Info,
                    IconName::Download,
                    title(available.as_ref()),
                )
                .detail(detail.clone())
                .theme(theme)
                .into_any_element()
            }));
        }
        Phase::Failed(code) => {
            let available = status.available.clone();
            out.push(Banner::new("update", move |theme| {
                Alert::new(
                    "mail-update",
                    AlertTone::Warning,
                    IconName::Download,
                    title(available.as_ref()),
                )
                .detail(problem(code))
                .action(later("mail-update-later", |cx| {
                    set(cx, |s| s.phase = Phase::Idle)
                }))
                .action(download("mail-update-download"))
                .theme(theme)
                .into_any_element()
            }));
        }
        Phase::Idle | Phase::Checking => match offered.clone() {
            Some(available) => {
                let blocked = status.blocked;
                out.push(Banner::new("update", move |theme| {
                    offer(&available, blocked).theme(theme).into_any_element()
                }));
            }
            None if state.cant_check || status.check_stalled => {
                out.push(Banner::new("update-unchecked", |theme| {
                    Alert::new(
                        "mail-update-unchecked",
                        AlertTone::Warning,
                        IconName::ArrowsRotate,
                        m::desktop_update_cant_check(),
                    )
                    .action(later("mail-update-unchecked-later", |cx| {
                        set(cx, |s| s.cant_check = false)
                    }))
                    .action(download("mail-update-unchecked-download"))
                    .theme(theme)
                    .into_any_element()
                }));
            }
            None => {}
        },
    }
    let notes = (snap.phase != Phase::Installing && snap.notes_open)
        .then(|| offered.and_then(|a| a.notes))
        .flatten();
    if let Some(notes) = notes {
        out.push(Banner::new("update-notes", move |theme| {
            notes_panel(notes.clone(), theme)
        }));
    }
    out
}

fn title(available: Option<&updates::Available>) -> String {
    match available {
        Some(available) => m::mail_update_available(&available.version),
        None => m::settings_about_installing().to_owned(),
    }
}

fn progress_text(progress: Option<Progress>, restarting: bool) -> String {
    if restarting {
        return m::mail_update_progress_restart().to_owned();
    }
    match progress {
        None | Some(Progress::Starting) => m::mail_update_progress_starting().to_owned(),
        Some(Progress::Verifying) => m::mail_update_progress_verify().to_owned(),
        Some(p) => match p.percent() {
            Some(percent) => m::mail_update_progress_percent(percent),
            None => m::mail_update_progress_downloading().to_owned(),
        },
    }
}

fn small(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .variant(Variant::Neutral)
        .size(Size::Sm)
        .label(label)
}

fn later(id: &'static str, f: impl Fn(&mut App) + 'static) -> Button {
    small(id, m::mail_update_later()).on_click(move |_, _, cx| f(cx))
}

fn download(id: &'static str) -> Button {
    small(id, m::desktop_update_download())
        .primary()
        .trailing(IconName::ArrowUpRightFromSquare)
        .on_click(|_, _, _| crate::mail::open_latest_release())
}

fn offer(available: &updates::Available, blocked: Option<&'static str>) -> Alert {
    let has_notes = available.notes.is_some();
    let snooze = available.version.clone();
    let alert = Alert::new(
        "mail-update",
        if blocked.is_some() {
            AlertTone::Warning
        } else {
            AlertTone::Info
        },
        IconName::Download,
        m::mail_update_available(&available.version),
    )
    .detail(match blocked {
        Some(code) => problem(code),
        None => m::mail_update_detail(),
    })
    .action(
        small("mail-update-notes-toggle", m::mail_update_release_notes())
            .icon(IconName::ArrowUpRightFromSquare)
            .on_click(move |_, _, cx| {
                if has_notes {
                    toggle_notes(cx)
                } else {
                    crate::mail::open_latest_release()
                }
            }),
    )
    .action(later("mail-update-later", move |cx| {
        let snooze = snooze.clone();
        set(cx, move |s| {
            s.updater.updates().snooze(&snooze);
            s.notes_open = false;
        })
    }));
    match blocked {
        Some(_) => alert.action(download("mail-update-download")),
        None => {
            let version = available.version.clone();
            alert.action(
                Button::new("mail-update-install")
                    .primary()
                    .size(Size::Sm)
                    .label(m::mail_update_install())
                    .on_click(move |_, _, cx| install(version.clone(), cx)),
            )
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
        .child(Text::new("text".into(), SharedString::from(notes)))
        .into_any_element()
}
