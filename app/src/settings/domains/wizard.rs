use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use thelemail_ui::zoom::px;

use gpui_kit::base::Link as LinkRoot;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, ElementId, Entity, FontWeight,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Text, Window, div, relative,
};
use thelemail_core::addresses::model::dedupe_addresses;
use thelemail_core::api::domains::{CheckStage, CustomDomain, DnsRecord, DomainStatus};
use thelemail_core::domains::errors::{check_error, check_message};
use thelemail_core::domains::poll::CHECK_EVERY;
use thelemail_core::domains::{
    DOMAIN_STEPS, DomainStep, LADDER, StageCheckState, can_request_check, check_running,
    is_dormant, ownership_lapsing, reachable_step, reason_message, reason_stage, reason_stands,
    resume_step, stage_check_state, step_complete, step_reachable, step_running, store, usable,
};
use thelemail_i18n::m;
use thelemail_ui::button::Button;
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::rich::Spans;
use thelemail_ui::settings::{GROUP_GAP, SettingsCard};
use thelemail_ui::state::Resource;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS, RADIUS_PILL};

use super::polling::{Polling, Run, clock};
use super::records::{CheckView, NoteTone, OnCopy, check_status, note, record_list};
use super::{Ctx, can_manage, is_gone, load, moment, server_now, text, watch};
use crate::router::SettingsSection;
use crate::services::Services;
use crate::settings::addresses::launch_alias_on;
use crate::settings::ceremony::{HostEvent, Kind};
use crate::settings::task;

const COPIED_FOR: Duration = Duration::from_millis(1600);
const DOT: f32 = 26.0;

pub struct Wizard {
    ctx: Ctx,
    domain_id: String,
    picked: Option<DomainStep>,
    starting: bool,
    start_error: Option<(CheckStage, String)>,
    copied: Option<String>,
    polling: Option<Polling>,
    _clock: Task<()>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, domain_id: String, window: &mut Window, cx: &mut App) -> Entity<Wizard> {
    cx.new(|cx| Wizard::new(ctx, domain_id, window, cx))
}

fn load_detail(cx: &App, account_id: &str, domain_id: &str) {
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let account_id = account_id.to_owned();
    let domain_id = domain_id.to_owned();
    services.runtime().spawn(async move {
        store::load_detail(&core, &account_id, &domain_id).await;
    });
}

fn bold(
    id: &'static str,
    rich: &thelemail_i18n::Rich,
    color: ColorToken,
    theme: Theme,
) -> AnyElement {
    text(13.0, color, theme)
        .line_height(relative(1.55))
        .child(Spans::new(rich).text(id, &theme))
        .into_any_element()
}

impl Wizard {
    fn new(ctx: Ctx, domain_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host = ctx.host.clone();
        let completed = cx.subscribe(&host, |this: &mut Self, _, event: &HostEvent, cx| {
            let HostEvent::Completed(kind) = event;
            if matches!(kind, Kind::Alias) {
                load_detail(cx, &this.ctx.account_id, &this.domain_id);
            }
        });
        let subscriptions = vec![watch(ctx.account_id.clone(), window, cx), completed];
        load(cx, &ctx.account_id);
        load_detail(cx, &ctx.account_id, &domain_id);
        Self {
            ctx,
            domain_id,
            picked: None,
            starting: false,
            start_error: None,
            copied: None,
            polling: None,
            _clock: clock(cx),
            _subscriptions: subscriptions,
        }
    }

    pub fn is_for(&self, domain_id: &str) -> bool {
        self.domain_id == domain_id
    }

    fn sync_polling(&mut self, running: bool, window: &mut Window, cx: &mut Context<Self>) {
        match (running, self.polling.is_some()) {
            (true, false) => {
                let core = cx.global::<Services>().core().clone();
                let account_id: Arc<str> = self.ctx.account_id.as_str().into();
                let domain_id: Arc<str> = self.domain_id.as_str().into();
                let run: Run = Rc::new(move || {
                    let core = core.clone();
                    let account_id = account_id.clone();
                    let domain_id = domain_id.clone();
                    Box::pin(async move {
                        store::load_detail(&core, &account_id, &domain_id).await;
                    })
                });
                self.polling = Some(Polling::start(CHECK_EVERY, run, window, cx));
            }
            (false, true) => self.polling = None,
            _ => {}
        }
    }

    fn go(&mut self, step: DomainStep, cx: &mut Context<Self>) {
        self.picked = Some(step);
        cx.notify();
    }

    fn copy(&mut self, key: String, value: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.copied = Some(key.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied.as_deref() == Some(key.as_str()) {
                    this.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_check(&mut self, stage: CheckStage, cx: &mut Context<Self>) {
        if self.starting {
            return;
        }
        self.starting = true;
        self.start_error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let account_id = self.ctx.account_id.clone();
        let domain_id = self.domain_id.clone();
        let asked = stage.clone();
        task::run(
            cx,
            async move { store::start_check(&core, &account_id, &domain_id, &asked).await },
            move |this, result, cx| {
                this.starting = false;
                if let Err(err) = result {
                    tracing::warn!("domains: check failed: {err:?}");
                    this.start_error =
                        check_message(&check_error(&err), server_now(cx)).map(|text| (stage, text));
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn rail(
        &self,
        d: &CustomDomain,
        current: DomainStep,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let steps =
            DOMAIN_STEPS.into_iter().enumerate().map(|(i, step)| {
                let done = step_complete(d, step);
                let running = step_running(d, step) && !done;
                let reachable = step_reachable(d, step);
                let on = step == current;
                let (dot_bg, dot_fg, border) = if done {
                    (
                        ColorToken::Success500,
                        ColorToken::Surface,
                        ColorToken::Success500,
                    )
                } else if on {
                    (
                        ColorToken::Pine500,
                        ColorToken::Surface,
                        ColorToken::Pine500,
                    )
                } else if running {
                    (
                        ColorToken::Pine100,
                        ColorToken::Pine700,
                        ColorToken::Pine500,
                    )
                } else {
                    (
                        ColorToken::Surface,
                        ColorToken::FgFaint,
                        ColorToken::BorderStrong,
                    )
                };
                let glyph = if done {
                    Icon::hidden(IconName::Check)
                        .size(13.0)
                        .color(theme.color(dot_fg))
                        .into_any_element()
                } else if running {
                    Icon::hidden(IconName::Clock)
                        .size(13.0)
                        .color(theme.color(dot_fg))
                        .into_any_element()
                } else {
                    text(12.0, dot_fg, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(step.number().to_string())
                        .into_any_element()
                };
                let accessible = match (done, running) {
                    (true, _) => format!("{} · {}", step.label(), m::settings_step_completed()),
                    (_, true) => format!("{} · {}", step.label(), m::settings_step_running()),
                    _ => step.label().to_owned(),
                };
                let this = cx.weak_entity();
                let item =
                    LinkRoot::new(SharedString::from(format!("domain-rail-{}", step.as_str())))
                        .accessibility_label(SharedString::from(accessible))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .when(reachable, |el| {
                            el.cursor_pointer().on_activate(move |_, _, cx| {
                                let _ = this.update(cx, |this, cx| this.go(step, cx));
                            })
                        })
                        .when(!reachable, |el| el.opacity(0.55))
                        .child(
                            div()
                                .flex_none()
                                .size(px(DOT))
                                .rounded(px(RADIUS_PILL))
                                .border_1()
                                .border_color(theme.color(border))
                                .bg(theme.color(dot_bg))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(glyph),
                        )
                        .child(
                            text(
                                12.5,
                                if on {
                                    ColorToken::FgStrong
                                } else if done {
                                    ColorToken::FgMuted
                                } else {
                                    ColorToken::FgFaint
                                },
                                theme,
                            )
                            .when(on, |el| el.font_weight(FontWeight::SEMIBOLD))
                            .whitespace_nowrap()
                            .child(step.label()),
                        );
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when(i + 1 < DOMAIN_STEPS.len(), |el| el.flex_1())
                    .child(item)
                    .when(i + 1 < DOMAIN_STEPS.len(), |el| {
                        el.child(div().flex_1().min_w(px(12.0)).h(px(1.0)).bg(theme.color(
                            if done {
                                ColorToken::Success500
                            } else {
                                ColorToken::Border
                            },
                        )))
                    })
            });
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .children(steps)
            .into_any_element()
    }

    fn banner(&self, d: &CustomDomain, manage: bool, theme: Theme, cx: &App) -> Option<AnyElement> {
        let account_id = &self.ctx.account_id;
        if ownership_lapsing(d)
            && let (Some(since), Some(release)) = (
                d.ownership_missing_since.as_deref(),
                d.release_at.as_deref(),
            )
        {
            let since = moment(since, account_id, cx);
            let deadline = moment(release, account_id, cx);
            let rich = if manage {
                m::settings_domains_lapse_note(&d.domain, since, deadline)
            } else {
                m::settings_domains_lapse_note_member(&d.domain, since, deadline)
            };
            return Some(note(
                "domain-lapse",
                IconName::TriangleExclamation,
                NoteTone::Bad,
                bold("text", &rich, ColorToken::Danger700, theme),
                theme,
            ));
        }
        is_dormant(d).then(|| {
            note(
                "domain-paused",
                IconName::CircleInfo,
                NoteTone::Warn,
                Text::new(
                    "text".into(),
                    if manage {
                        m::settings_domains_paused_note()
                    } else {
                        m::settings_domains_paused_note_member()
                    }
                    .into(),
                ),
                theme,
            )
        })
    }

    fn records_pane(
        &self,
        d: &CustomDomain,
        records: Option<&[DnsRecord]>,
        stage: &CheckStage,
        now: i64,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(records) = records else {
            return LoadState::loading("domain-records-loading", m::common_loading())
                .rows(2)
                .theme(theme)
                .into_any_element();
        };
        let phase: Vec<&DnsRecord> = records.iter().filter(|r| &r.phase == stage).collect();
        let missing_fail = stage_check_state(d, stage) == StageCheckState::Expired
            || (d.status == DomainStatus::Failed && d.check.is_none());
        let this = cx.weak_entity();
        let on_copy: OnCopy = Rc::new(move |key, value, cx| {
            let _ = this.update(cx, |this, cx| this.copy(key, value, cx));
        });
        record_list(
            &phase,
            missing_fail,
            now,
            self.copied.as_deref(),
            on_copy,
            theme,
        )
    }

    fn recipients(
        &self,
        d: &CustomDomain,
        manage: bool,
        theme: Theme,
        cx: &App,
    ) -> Vec<AnyElement> {
        let core = cx.global::<Services>().core();
        let own = core
            .addresses()
            .get(&self.ctx.account_id)
            .data()
            .cloned()
            .unwrap_or_default();
        let workspace = core
            .addresses()
            .settings(&self.ctx.account_id)
            .data()
            .map(|s| s.workspace_addresses.clone())
            .unwrap_or_default();
        let listed = if manage {
            dedupe_addresses(&[&own, &workspace])
        } else {
            dedupe_addresses(&[&own])
        };
        let visible: Vec<_> = listed
            .into_iter()
            .filter(|a| a.custom_domain_id.as_deref() == Some(d.id.as_str()))
            .collect();
        let count = u64::try_from(d.address_count.max(0)).unwrap_or(0);
        let mut out = vec![bold(
            "lede",
            &m::settings_domains_wizard_recipients_lede(),
            ColorToken::Fg,
            theme,
        )];
        if !visible.is_empty() {
            let rows = visible.into_iter().map(|a| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .border_1()
                    .border_color(theme.color(ColorToken::Border))
                    .rounded(px(8.0))
                    .child(
                        Icon::hidden(IconName::At)
                            .size(14.0)
                            .color(theme.color(ColorToken::FgMuted)),
                    )
                    .child(
                        super::mono(13.0, ColorToken::FgStrong, theme).child(Text::new(
                            ElementId::Name(format!("recipient-{}-email", a.email).into()),
                            a.email.clone().into(),
                        )),
                    )
                    .children(a.name.clone().filter(|n| !n.trim().is_empty()).map(|n| {
                        text(12.5, ColorToken::FgMuted, theme).child(Text::new(
                            ElementId::Name(format!("recipient-{}-name", a.email).into()),
                            n.into(),
                        ))
                    }))
            });
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(rows)
                    .into_any_element(),
            );
        } else if count > 0 {
            out.push(note(
                "domain-address-count",
                IconName::At,
                NoteTone::Plain,
                Text::new(
                    "text".into(),
                    m::settings_domains_wizard_address_count(count).into(),
                ),
                theme,
            ));
        }
        if count == 0 {
            out.push(note(
                "domain-no-addresses",
                IconName::TriangleExclamation,
                NoteTone::Warn,
                Text::new(
                    "text".into(),
                    m::settings_domains_wizard_no_addresses().into(),
                ),
                theme,
            ));
        }
        let ctx = self.ctx.clone();
        let domain_id = d.id.clone();
        out.push(
            div()
                .flex()
                .child(
                    Button::new("domain-add-address")
                        .tonal()
                        .icon(IconName::Plus)
                        .label(m::settings_domains_wizard_add_address())
                        .disabled(!manage || !usable(d))
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            launch_alias_on(&ctx, domain_id.clone(), window, cx)
                        }),
                )
                .into_any_element(),
        );
        out.push(note(
            "domain-invite-note",
            IconName::CircleInfo,
            NoteTone::Plain,
            Text::new(
                "text".into(),
                m::settings_domains_wizard_invite_note().into(),
            ),
            theme,
        ));
        out
    }

    fn done(&self, d: &CustomDomain, theme: Theme) -> AnyElement {
        let count = u64::try_from(d.address_count.max(0)).unwrap_or(0);
        let stat = |id: String, label: String| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(RADIUS_PILL))
                .bg(theme.color(ColorToken::Success100))
                .child(
                    Icon::hidden(IconName::Check)
                        .size(12.0)
                        .color(theme.color(ColorToken::Success700)),
                )
                .child(
                    text(12.0, ColorToken::Success700, theme)
                        .child(Text::new(ElementId::Name(id.into()), label.into())),
                )
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .py(px(14.0))
            .child(
                div()
                    .flex_none()
                    .size(px(48.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(theme.color(ColorToken::Success100))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::hidden(IconName::Check)
                            .size(24.0)
                            .color(theme.color(ColorToken::Success700)),
                    ),
            )
            .child({
                let live = SharedString::from(m::settings_domains_wizard_live(&d.domain));
                div()
                    .id("domain-live")
                    .role(Role::Heading)
                    .aria_level(3)
                    .aria_label(live.clone())
                    .font_family(FONT_SANS.name)
                    .text_size(px(17.0 * FONT_SANS.size_adjust))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.color(ColorToken::FgStrong))
                    .child(live)
            })
            .child(
                text(13.0, ColorToken::FgMuted, theme)
                    .max_w(px(460.0))
                    .text_center()
                    .child(Text::new(
                        "domain-done-desc".into(),
                        m::settings_domains_wizard_done_desc().into(),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.0))
                    .children(
                        LADDER
                            .into_iter()
                            .map(|s| stat(format!("stat-{}", s.as_str()), s.label().to_owned())),
                    )
                    .child(stat(
                        "stat-addresses".to_owned(),
                        m::settings_domains_wizard_address_count(count),
                    )),
            )
            .into_any_element()
    }

    fn title(d: &CustomDomain, step: DomainStep) -> String {
        match step {
            DomainStep::Ownership => m::settings_domains_wizard_ownership_title(&d.domain),
            DomainStep::Sending => m::settings_domains_wizard_sending_title(&d.domain),
            DomainStep::Recipients => m::settings_domains_wizard_recipients_title().to_owned(),
            DomainStep::Routing => m::settings_domains_wizard_routing_title().to_owned(),
            DomainStep::Done => m::settings_domains_wizard_done_title().to_owned(),
        }
    }

    fn error_line(&self, d: &CustomDomain, step: DomainStep, theme: Theme) -> Option<AnyElement> {
        let phase = step.phase()?;
        if let Some((stage, text)) = &self.start_error
            && *stage == phase
        {
            return Some(note(
                "domain-start-error",
                IconName::CircleExclamation,
                NoteTone::Bad,
                Text::new("text".into(), text.clone().into()),
                theme,
            ));
        }
        let stored = d.last_error.as_ref()?;
        let applies = d.check.is_none()
            && reason_stands(d, Some(stored))
            && reason_stage(stored).or_else(|| d.actionable_stage.clone()) == Some(phase);
        applies
            .then(|| reason_message(Some(stored)))
            .flatten()
            .map(|reason| {
                note(
                    "domain-stored-error",
                    IconName::CircleExclamation,
                    NoteTone::Warn,
                    Text::new("text".into(), reason.into()),
                    theme,
                )
            })
    }

    fn footer(
        &self,
        d: &CustomDomain,
        step: DomainStep,
        manage: bool,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = cx.weak_entity();
        let check = cx.weak_entity();
        let forward = cx.weak_entity();
        let open = self.ctx.open.clone();
        let may_check = step
            .phase()
            .filter(|stage| can_request_check(d, stage, manage));
        let can_continue = step_complete(d, step) && step_reachable(d, step.next());
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(18.0))
            .py(px(14.0))
            .when(step != DomainStep::Ownership, |el| {
                el.child(
                    Button::new("domain-back")
                        .icon(IconName::ArrowLeft)
                        .label(m::common_back())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let _ = back.update(cx, |this, cx| this.go(step.previous(), cx));
                        }),
                )
            })
            .child(div().flex_1())
            .when_some(may_check, |el, stage| {
                el.child(
                    Button::new("domain-check-dns")
                        .icon(IconName::ArrowsRotate)
                        .label(m::settings_domains_wizard_check_dns())
                        .busy(self.starting)
                        .busy_label(m::settings_domains_wizard_checking())
                        .disabled(self.starting)
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let stage = stage.clone();
                            let _ = check.update(cx, |this, cx| this.start_check(stage, cx));
                        }),
                )
            })
            .map(|el| {
                if step == DomainStep::Done {
                    el.child(
                        Button::new("domain-all")
                            .primary()
                            .label(m::settings_domains_wizard_all_domains())
                            .trailing(IconName::ArrowRight)
                            .theme(theme)
                            .on_click(move |_, _, cx| open(SettingsSection::Domains, cx)),
                    )
                } else {
                    el.child(
                        Button::new("domain-continue")
                            .primary()
                            .label(m::common_continue())
                            .trailing(IconName::ArrowRight)
                            .disabled(!can_continue)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                let _ = forward.update(cx, |this, cx| this.go(step.next(), cx));
                            }),
                    )
                }
            })
            .into_any_element()
    }

    fn missing(&self, theme: Theme, cx: &App) -> AnyElement {
        let account_id = self.ctx.account_id.clone();
        let domain_id = self.domain_id.clone();
        let open = self.ctx.open.clone();
        if is_gone(cx, &account_id, &domain_id) {
            return EmptyState::new("domain-gone", m::settings_domains_not_found())
                .icon(IconName::Globe)
                .action(
                    Button::new("domain-gone-back")
                        .label(m::settings_domains_wizard_all_domains())
                        .icon(IconName::ArrowLeft)
                        .theme(theme)
                        .on_click(move |_, _, cx| open(SettingsSection::Domains, cx)),
                )
                .theme(theme)
                .into_any_element();
        }
        let failed = matches!(
            cx.global::<Services>()
                .core()
                .domains()
                .detail(&account_id, &domain_id),
            Resource::Failed { data: None, .. }
        );
        if failed {
            LoadState::error("domain-failed", m::settings_domains_load_failed())
                .on_retry(move |_, _, cx| load_detail(cx, &account_id, &domain_id))
                .theme(theme)
                .into_any_element()
        } else {
            LoadState::loading("domain-loading", m::settings_domains_loading_one())
                .rows(3)
                .theme(theme)
                .into_any_element()
        }
    }
}

impl Render for Wizard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let account_id = self.ctx.account_id.clone();
        let detail = cx
            .global::<Services>()
            .core()
            .domains()
            .detail(&account_id, &self.domain_id);
        let gone = is_gone(cx, &account_id, &self.domain_id);
        let domain = (!gone)
            .then(|| {
                cx.global::<Services>()
                    .core()
                    .domains()
                    .domain(&account_id, &self.domain_id)
            })
            .flatten();
        self.sync_polling(domain.as_ref().is_some_and(check_running), window, cx);
        let lede = text(13.5, ColorToken::FgMuted, theme).child(Text::new(
            "domain-setup-desc".into(),
            m::settings_domains_setup_desc().into(),
        ));
        let Some(d) = domain else {
            return div()
                .flex()
                .flex_col()
                .gap(px(GROUP_GAP * 0.5))
                .child(lede)
                .child(self.missing(theme, cx))
                .into_any_element();
        };
        let manage = can_manage(cx, &account_id);
        let now = server_now(cx);
        let step = reachable_step(&d, self.picked.unwrap_or_else(|| resume_step(&d)));
        let records = detail.data().map(|r| r.records.clone());
        let mut pane: Vec<AnyElement> = Vec::new();
        pane.extend(self.banner(&d, manage, theme, cx));
        match step {
            DomainStep::Ownership | DomainStep::Sending | DomainStep::Routing => {
                let stage = step.phase().unwrap_or(CheckStage::Ownership);
                pane.push(match step {
                    DomainStep::Ownership => text(13.0, ColorToken::Fg, theme)
                        .line_height(relative(1.55))
                        .child(Text::new(
                            "lede".into(),
                            m::settings_domains_wizard_ownership_lede().into(),
                        ))
                        .into_any_element(),
                    DomainStep::Sending => bold(
                        "lede",
                        &m::settings_domains_wizard_sending_lede(&d.domain),
                        ColorToken::Fg,
                        theme,
                    ),
                    _ => bold(
                        "lede",
                        &m::settings_domains_wizard_routing_lede(&d.domain),
                        ColorToken::Fg,
                        theme,
                    ),
                });
                pane.push(self.records_pane(&d, records.as_deref(), &stage, now, theme, cx));
                let can_start = can_request_check(&d, &stage, manage);
                pane.extend(check_status(
                    CheckView {
                        domain: &d,
                        stage: &stage,
                        now,
                        manage,
                        can_start,
                        account_id: &account_id,
                    },
                    theme,
                    cx,
                ));
            }
            DomainStep::Recipients => pane.extend(self.recipients(&d, manage, theme, cx)),
            DomainStep::Done => pane.push(self.done(&d, theme)),
        }
        pane.extend(self.error_line(&d, step, theme));
        let rail = self.rail(&d, step, theme, cx);
        let footer = self.footer(&d, step, manage, theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(lede)
            .child(rail)
            .child(
                SettingsCard::new("domain-wizard-card")
                    .title(Self::title(&d, step))
                    .theme(theme)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(14.0))
                            .px(px(18.0))
                            .py(px(18.0))
                            .children(pane),
                    )
                    .child(footer),
            )
            .into_any_element()
    }
}
