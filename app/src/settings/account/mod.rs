mod delete;
mod dialogs;
mod family;
mod member;
mod membership;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, ElementId, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Text, Window, div, relative,
};
use thelemail_core::account::plans::{self, StoreStep};
use thelemail_core::account::{self, Billing, EXPORT_TOOL_URL};
use thelemail_core::api::ApiError;
use thelemail_core::api::billing::{
    self as billing_api, PlanCode, SubscriptionStatus, WorkspaceType,
};
use thelemail_core::api::domains::CustomDomain;
use thelemail_core::domains::{self, store};
use thelemail_core::members::{self, Membership, rules};
use thelemail_core::{CoreEvent, lifecycle, shell};
use thelemail_i18n::m;
use thelemail_ui::badge::{Badge, BadgeTone};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::feedback::Link;
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::settings::{GROUP_GAP, SettingsCard, SettingsRow, UpgradeNudge};
use thelemail_ui::state::Resource;
use thelemail_ui::storage_meter::StorageMeter;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL};
use thelemail_ui::zoom::px;

use self::delete::DeleteCeremony;
use self::dialogs::{DialogEvent, LeaveFamily, RemoveMember};
use self::family::{FamilyInvite, FamilyStart};
use self::member::AddMember;
use self::membership::Rows;
use super::addresses::{Ctx, text};
use super::ceremony::Kind;
use super::domains::warn_line;
use super::security::{date_style, declined, fmt_date};
use super::task;
use crate::bridge::{Hub, HubEvent};
use crate::router::LifecyclePage;
use crate::services::Services;

const PLAN_WAIT: f32 = 200.0;

pub(crate) fn load(cx: &App, account_id: &str) {
    let services = cx.global::<Services>();
    let core = services.core().clone();
    let id = account_id.to_owned();
    services.runtime().spawn(async move {
        tokio::join!(
            members::load(&core, &id),
            account::load_billing(&core, &id),
            store::load(&core, &id),
            account::load_profile(&core, &id),
            account::load_settings(&core, &id),
        );
    });
}

fn watch(account_id: String, window: &mut Window, cx: &mut Context<Account>) -> Subscription {
    let hub = cx.global::<Hub>().0.clone();
    cx.subscribe_in(&hub, window, move |_, _, event, _, cx| {
        let HubEvent::Core(event) = event else {
            return;
        };
        match event {
            CoreEvent::MembersChanged { account_id: id }
            | CoreEvent::BillingChanged { account_id: id }
            | CoreEvent::DomainsChanged { account_id: id }
            | CoreEvent::ProfileChanged { account_id: id }
            | CoreEvent::SettingsChanged { account_id: id }
                if *id == account_id =>
            {
                cx.notify()
            }
            _ => {}
        }
    })
}

pub(crate) fn membership(cx: &App, account_id: &str) -> Resource<Membership, ApiError> {
    cx.global::<Services>().core().members().get(account_id)
}

pub(crate) fn billing(cx: &App, account_id: &str) -> Option<Billing> {
    cx.global::<Services>()
        .core()
        .account()
        .billing(account_id)
        .data()
        .cloned()
}

pub(crate) fn custom_domains(cx: &App, account_id: &str) -> Vec<CustomDomain> {
    cx.global::<Services>()
        .core()
        .domains()
        .list(account_id)
        .data()
        .map(|l| l.domains.clone())
        .unwrap_or_default()
}

pub(crate) fn seat_limit(billing: Option<&Billing>) -> Option<u32> {
    billing.and_then(|b| plans::seat_limit_for(b.plan.as_ref(), b.subscription.seats))
}

pub(crate) fn web_origin(cx: &App) -> String {
    cx.global::<Services>()
        .core()
        .net()
        .config()
        .web_origin
        .clone()
}

pub(crate) fn open_url(url: &str) {
    if let Err(err) = shell::open_external(url) {
        tracing::warn!("account: could not open {url}: {err}");
    }
}

pub(crate) fn points(
    id: &'static str,
    items: Vec<(IconName, String)>,
    danger: bool,
    theme: Theme,
) -> AnyElement {
    let tint = if danger {
        ColorToken::Danger700
    } else {
        ColorToken::Pine600
    };
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(11.0))
        .children(items.into_iter().enumerate().map(|(i, (icon, line))| {
            div()
                .flex()
                .items_start()
                .gap(px(11.0))
                .child(
                    div()
                        .flex_none()
                        .pt(px(1.0))
                        .child(Icon::hidden(icon).size(16.0).color(theme.color(tint))),
                )
                .child(
                    text(13.0, ColorToken::FgMuted, theme)
                        .flex_1()
                        .child(Text::new(ElementId::named_usize("point", i), line.into())),
                )
        }))
        .into_any_element()
}

pub(crate) fn callout(
    id: impl Into<ElementId>,
    icon: IconName,
    ok: bool,
    lead: impl Into<SharedString>,
    rest: impl Into<SharedString>,
    theme: Theme,
) -> AnyElement {
    let (bg, edge, tint) = if ok {
        (
            ColorToken::Success100,
            ColorToken::Success500,
            ColorToken::Success700,
        )
    } else {
        (
            ColorToken::BgSunken,
            ColorToken::BorderStrong,
            ColorToken::FgMuted,
        )
    };
    div()
        .id(id.into())
        .flex()
        .items_start()
        .gap(px(11.0))
        .px(px(15.0))
        .py(px(13.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(theme.color(edge))
        .bg(theme.color(bg))
        .child(
            div()
                .flex_none()
                .pt(px(1.0))
                .child(Icon::hidden(icon).size(17.0).color(theme.color(tint))),
        )
        .child(
            text(12.5, ColorToken::Fg, theme)
                .flex_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(Text::new("lead".into(), lead.into())),
                )
                .child(div().child(Text::new("rest".into(), rest.into()))),
        )
        .into_any_element()
}

pub(crate) fn reminder(icon: Option<IconName>, line: AnyElement, theme: Theme) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(7.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded_full()
        .bg(theme.color(ColorToken::Pine100))
        .font_family(FONT_SANS.name)
        .text_size(px(12.0 * FONT_SANS.size_adjust))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.color(ColorToken::Pine700))
        .children(icon.map(|icon| {
            Icon::hidden(icon)
                .size(15.0)
                .color(theme.color(ColorToken::Pine700))
        }))
        .child(div().min_w_0().child(line))
        .into_any_element()
}

pub(crate) struct InviteLink<'a> {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub link: &'a str,
    pub copy: &'static str,
    pub copied: bool,
}

pub(crate) fn invite_link_box(
    spec: InviteLink<'_>,
    theme: Theme,
    on_copy: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("{}-box", spec.id)))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(theme.color(ColorToken::BorderStrong))
        .bg(theme.color(ColorToken::BgRaised))
        .text_left()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(
                    Icon::hidden(IconName::Link)
                        .size(14.0)
                        .color(theme.color(ColorToken::FgMuted)),
                )
                .child(
                    text(11.5, ColorToken::FgMuted, theme)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(Text::new("label".into(), spec.label.into())),
                )
                .child(
                    text(11.0, ColorToken::FgFaint, theme)
                        .ml_auto()
                        .child(Text::new("note".into(), spec.note.into())),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(FONT_MONO.name)
                        .text_size(px(11.5 * FONT_MONO.size_adjust))
                        .line_height(relative(1.45))
                        .text_color(theme.color(ColorToken::Pine700))
                        .child(Text::new("link".into(), spec.link.to_owned().into())),
                )
                .child(
                    Button::new(spec.id)
                        .variant(Variant::Neutral)
                        .size(Size::Sm)
                        .icon(if spec.copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        })
                        .label(if spec.copied {
                            m::common_copied()
                        } else {
                            spec.copy
                        })
                        .theme(theme)
                        .on_click(move |_, window, cx| on_copy(window, cx)),
                ),
        )
        .into_any_element()
}

pub(crate) fn copy_link(link: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(link.to_owned()));
}

fn muted(color: Hsla, factor: f32) -> Hsla {
    Hsla {
        a: color.a * factor,
        ..color
    }
}

pub struct Account {
    ctx: Ctx,
    email: String,
    portal_busy: bool,
    portal_error: Option<&'static str>,
    rows: Rows,
    leaving: Option<Entity<LeaveFamily>>,
    removing: Option<Entity<RemoveMember>>,
    _subscriptions: Vec<Subscription>,
}

pub fn new(ctx: Ctx, email: String, window: &mut Window, cx: &mut App) -> Entity<Account> {
    cx.new(|cx| Account::new(ctx, email, window, cx))
}

impl Account {
    fn new(ctx: Ctx, email: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![watch(ctx.account_id.clone(), window, cx)];
        load(cx, &ctx.account_id);
        Self {
            ctx,
            email,
            portal_busy: false,
            portal_error: None,
            rows: Rows::default(),
            leaving: None,
            removing: None,
            _subscriptions: subscriptions,
        }
    }

    fn launch_family_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ctx.account_id.clone();
        let view = cx.new(|cx| FamilyStart::new(id, window, cx));
        self.ctx
            .host
            .update(cx, |host, cx| host.launch(Kind::FamilyStart, view, cx));
    }

    fn launch_invite(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ctx.account_id.clone();
        if existing {
            let email = self.email.clone();
            let view = cx.new(|cx| FamilyInvite::new(id, email, window, cx));
            self.ctx
                .host
                .update(cx, |host, cx| host.launch(Kind::FamilyInvite, view, cx));
            return;
        }
        let business = membership(cx, &id)
            .data()
            .is_some_and(|ws| ws.workspace.kind == WorkspaceType::Business);
        let view = cx.new(|cx| AddMember::new(id, business, window, cx));
        self.ctx.host.update(cx, |host, cx| {
            host.launch(Kind::Member { business }, view, cx)
        });
    }

    fn launch_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ctx.account_id.clone();
        let email = self.email.clone();
        let view = cx.new(|cx| DeleteCeremony::new(id, email, window, cx));
        self.ctx
            .host
            .update(cx, |host, cx| host.launch(Kind::Delete, view, cx));
    }

    fn ask_leave(&mut self, family: String, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.ctx.account_id.clone();
        let dialog = cx.new(|_| LeaveFamily::new(id, family));
        self._subscriptions.push(cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &DialogEvent, window, cx| {
                if *event == DialogEvent::Done {
                    thelemail_ui::overlay::Toasts::push(
                        window,
                        cx,
                        thelemail_ui::overlay::Toast::success(m::settings_family_left()),
                    );
                }
                this.leaving = None;
                cx.notify();
            },
        ));
        self.leaving = Some(dialog);
        cx.notify();
    }

    fn ask_remove(
        &mut self,
        member_id: String,
        name: String,
        email: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.ctx.account_id.clone();
        let dialog = cx.new(|_| RemoveMember::new(id, member_id, name, email));
        self._subscriptions.push(cx.subscribe_in(
            &dialog,
            window,
            |this, _, _: &DialogEvent, _, cx| {
                this.removing = None;
                cx.notify();
            },
        ));
        self.removing = Some(dialog);
        cx.notify();
    }

    fn open_portal(&mut self, store: Option<StoreStep>, cx: &mut Context<Self>) {
        if self.portal_busy {
            return;
        }
        if let Some(store) = store {
            self.portal_error = None;
            open_url(&store.url);
            cx.notify();
            return;
        }
        let core = cx.global::<Services>().core().clone();
        let id = self.ctx.account_id.clone();
        let Some(slot) = core.accounts().by_id(&id).map(|r| r.slot) else {
            return;
        };
        let return_url = format!(
            "{}/u/{slot}/settings/account",
            web_origin(cx).trim_end_matches('/')
        );
        self.portal_busy = true;
        self.portal_error = None;
        cx.notify();
        task::run(
            cx,
            async move { billing_api::portal_session(core.api(), &id, &return_url).await },
            |this, result, cx| {
                this.portal_busy = false;
                match result {
                    Ok(url) => {
                        if let Err(err) = shell::open_external(&url) {
                            tracing::warn!("account: could not open the billing portal: {err}");
                            this.portal_error = Some(m::settings_account_portal_failed());
                        }
                    }
                    Err(err) if declined(&err) => {}
                    Err(err) => {
                        tracing::warn!("account: billing portal failed: {err:?}");
                        this.portal_error = Some(plans::portal_error(&err));
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn plan_card(
        &self,
        ws: &Membership,
        billing: Option<&Billing>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = Some(&ws.workspace.kind);
        let owner = ws.is_owner(&self.ctx.account_id);
        let sub = billing.map(|b| &b.subscription);
        let plan = billing.and_then(|b| b.plan.as_ref());
        let code = sub.and_then(|s| s.plan_code.as_ref());
        let free = billing.is_some_and(Billing::is_free);
        let past_due = sub.is_some_and(|s| s.status == SubscriptionStatus::PastDue);
        let icon = match ws.workspace.kind {
            WorkspaceType::Business => IconName::Building,
            WorkspaceType::Family => IconName::Users,
            _ => IconName::User,
        };
        let name = match sub {
            Some(sub) => plans::plan_name(kind, sub, plan),
            None => plans::plan_label(kind, None),
        };
        let on_pine = theme.color(ColorToken::FgOnPine);
        let catalog = cx
            .global::<Services>()
            .core()
            .account()
            .catalog()
            .data()
            .is_some();
        let price: AnyElement = if free {
            div()
                .children(
                    plans::free_note(kind, code, plan, &ws.default_domain)
                        .map(|note| Text::new("price".into(), note.into())),
                )
                .into_any_element()
        } else if !catalog && code.is_some() {
            div()
                .w(px(PLAN_WAIT))
                .h(px(11.0))
                .rounded(px(3.0))
                .bg(muted(on_pine, 0.16))
                .into_any_element()
        } else if let Some(line) = sub.and_then(|s| plans::price_line(plan, s)) {
            let style = date_style(&self.ctx.account_id, cx);
            let renewal = sub
                .and_then(|s| s.current_period_end.as_deref().map(|end| (s, end)))
                .map(|(s, end)| {
                    let date = fmt_date(Some(end), &style);
                    if s.cancel_at_period_end {
                        m::settings_account_ends(date)
                    } else {
                        m::settings_account_renews(date)
                    }
                });
            let line = match renewal {
                Some(renewal) => format!("{line}\u{a0}· {renewal}"),
                None => line,
            };
            div()
                .child(Text::new("price".into(), line.into()))
                .into_any_element()
        } else {
            div()
                .child(Text::new(
                    "price".into(),
                    match ws.workspace.kind {
                        WorkspaceType::Personal => m::settings_account_personal_desc(),
                        WorkspaceType::Family => m::settings_account_family_desc(),
                        _ => m::settings_account_business_desc(),
                    }
                    .into(),
                ))
                .into_any_element()
        };
        let actions = owner
            .then(|| self.plan_actions(billing, theme, cx))
            .flatten();
        let top = div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(16.0))
            .px(px(18.0))
            .py(px(20.0))
            .bg(theme.color(ColorToken::BgInverse))
            .text_color(on_pine)
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(10.0 * FONT_MONO.size_adjust))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color(ColorToken::BrassOnInverse))
                            .child(Text::new(
                                "eyebrow".into(),
                                m::settings_account_current_plan().to_uppercase().into(),
                            )),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(Icon::hidden(icon).size(18.0).color(on_pine))
                            .child(
                                div()
                                    .font_family(FONT_SANS.name)
                                    .text_size(px(24.0 * FONT_SANS.size_adjust))
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(relative(1.1))
                                    .child(Text::new("name".into(), name.into())),
                            )
                            .when(past_due, |el| {
                                el.child(
                                    Badge::new(
                                        "account-past-due",
                                        m::settings_account_payment_problem(),
                                    )
                                    .tone(BadgeTone::Warning)
                                    .theme(theme),
                                )
                            }),
                    )
                    .child(
                        div()
                            .mt(px(6.0))
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.5 * FONT_MONO.size_adjust))
                            .line_height(relative(1.45))
                            .text_color(muted(on_pine, 0.72))
                            .child(price),
                    )
                    .when(past_due, |el| {
                        el.child(
                            div()
                                .mt(px(8.0))
                                .font_family(FONT_SANS.name)
                                .text_size(px(13.0 * FONT_SANS.size_adjust))
                                .text_color(theme.color(ColorToken::Warning500))
                                .child(Text::new(
                                    "past-due".into(),
                                    m::settings_account_past_due().into(),
                                )),
                        )
                    }),
            )
            .children(actions);
        let storage = sub.and_then(|s| {
            let (used, limit) = (s.storage_bytes_used?, s.storage_bytes_limit?);
            (limit > 0).then(|| {
                StorageMeter::new("account-storage", m::mail_sidebar_storage(), used, limit)
                    .inset()
                    .theme(theme)
            })
        });
        SettingsCard::new("account-plan")
            .theme(theme)
            .child(top)
            .children(storage)
            .children(self.portal_error.map(|error| {
                div().px(px(18.0)).py(px(12.0)).child(warn_line(
                    "account-portal-error",
                    error.to_owned(),
                    theme,
                ))
            }))
            .children(self.pending_line(sub, theme, cx))
            .into_any_element()
    }

    fn plan_actions(
        &self,
        billing: Option<&Billing>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let billing = billing?;
        let sub = &billing.subscription;
        let upgrade = self.ctx.upgrade.clone();
        let column = div().flex_none().flex().flex_col().gap(px(8.0));
        if billing.is_free() {
            return Some(
                column
                    .child(
                        Button::new("account-upgrade")
                            .primary()
                            .size(Size::Sm)
                            .label(m::settings_account_upgrade())
                            .on_inverse()
                            .theme(theme)
                            .on_click(move |_, _, cx| upgrade(cx)),
                    )
                    .into_any_element(),
            );
        }
        let live = matches!(
            sub.status,
            SubscriptionStatus::Active | SubscriptionStatus::PastDue
        );
        if !live {
            return Some(
                column
                    .child(
                        Button::new("account-choose")
                            .primary()
                            .size(Size::Sm)
                            .label(m::settings_account_choose_plan())
                            .on_inverse()
                            .theme(theme)
                            .on_click(move |_, _, cx| upgrade(cx)),
                    )
                    .into_any_element(),
            );
        }
        let store = plans::store_step(sub);
        let portal_label: SharedString = match &store {
            Some(store) => m::settings_account_manage_in_store(store.label).into(),
            None => m::settings_account_manage_billing().into(),
        };
        let this = cx.weak_entity();
        let slot = self.slot(cx);
        let free = slot.filter(|_| lifecycle::entry_point_visible(Some(sub)));
        let cancel =
            slot.filter(|_| sub.status == SubscriptionStatus::Active && !sub.cancel_at_period_end);
        Some(
            column
                .when(sub.status == SubscriptionStatus::Active, |el| {
                    el.child(
                        Button::new("account-change")
                            .ghost()
                            .size(Size::Sm)
                            .label(m::settings_account_change_plan())
                            .on_inverse()
                            .theme(theme)
                            .on_click(move |_, _, cx| upgrade(cx)),
                    )
                })
                .child(
                    Button::new("account-portal")
                        .ghost()
                        .size(Size::Sm)
                        .icon(IconName::ArrowUpRightFromSquare)
                        .label(portal_label)
                        .busy(self.portal_busy)
                        .busy_label(m::settings_account_opening())
                        .on_inverse()
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            let store = store.clone();
                            let _ = this.update(cx, |this, cx| this.open_portal(store, cx));
                        }),
                )
                .when_some(free, |el, slot| {
                    el.child(
                        Button::new("account-move-to-free")
                            .ghost()
                            .size(Size::Sm)
                            .label(m::settings_account_move_to_free())
                            .on_inverse()
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                crate::lifecycle::go(slot, LifecyclePage::Downgrade, cx)
                            }),
                    )
                })
                .when_some(cancel, |el, slot| {
                    el.child(
                        Button::new("account-cancel-plan")
                            .ghost()
                            .size(Size::Sm)
                            .label(m::settings_account_cancel_plan())
                            .on_inverse()
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                crate::lifecycle::go(slot, LifecyclePage::BillingCancel, cx)
                            }),
                    )
                })
                .into_any_element(),
        )
    }

    fn slot(&self, cx: &App) -> Option<u8> {
        cx.global::<Services>()
            .core()
            .accounts()
            .by_id(&self.ctx.account_id)
            .map(|record| record.slot)
    }

    fn pending_line(
        &self,
        sub: Option<&billing_api::Subscription>,
        theme: Theme,
        cx: &App,
    ) -> Option<AnyElement> {
        let style = date_style(&self.ctx.account_id, cx);
        let line = lifecycle::scheduled_line(sub, &style)?;
        let slot = self.slot(cx)?;
        Some(
            div()
                .px(px(18.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(warn_line("account-pending", line, theme))
                .child(
                    div().pl(px(12.0)).child(
                        Link::new("account-see-changes", m::settings_account_see_changes())
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                crate::lifecycle::go(slot, LifecyclePage::Downgrade, cx)
                            }),
                    ),
                )
                .into_any_element(),
        )
    }

    fn start_family(&self, owner: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let upgrade = self.ctx.upgrade.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .when(owner, |el| {
                el.child(
                    SettingsCard::new("account-start-family")
                        .title(m::settings_account_start_family())
                        .theme(theme)
                        .child(
                            SettingsRow::new("account-start-family-row")
                                .title(m::settings_account_start_family_row())
                                .description(m::settings_account_start_family_desc())
                                .control(
                                    Button::new("account-start-family-button")
                                        .tonal()
                                        .size(Size::Sm)
                                        .icon(IconName::Users)
                                        .label(m::settings_account_start_family())
                                        .theme(theme)
                                        .on_click(move |_, window, cx| {
                                            let _ = this.update(cx, |this, cx| {
                                                this.launch_family_start(window, cx)
                                            });
                                        }),
                                )
                                .theme(theme),
                        ),
                )
            })
            .child(
                UpgradeNudge::new(
                    "account-nudge-solo",
                    m::settings_account_nudge_solo_title(),
                    m::settings_account_nudge_solo_desc(),
                )
                .theme(theme)
                .on_click(move |_, _, cx| upgrade(cx)),
            )
            .into_any_element()
    }

    fn export_card(&self, theme: Theme) -> AnyElement {
        SettingsCard::new("account-export")
            .title(m::settings_account_export_title())
            .theme(theme)
            .child(
                SettingsRow::new("account-export-row")
                    .title(m::settings_account_export_row())
                    .description(m::settings_account_export_desc())
                    .control(
                        Button::new("account-export-button")
                            .variant(Variant::Neutral)
                            .size(Size::Sm)
                            .label(m::settings_account_export_button())
                            .trailing(IconName::ArrowUpRightFromSquare)
                            .theme(theme)
                            .on_click(|_, _, _| open_url(EXPORT_TOOL_URL)),
                    )
                    .theme(theme),
            )
            .into_any_element()
    }

    fn delete_card(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        SettingsCard::new("account-delete")
            .title(m::settings_account_delete_title())
            .danger()
            .theme(theme)
            .child(
                SettingsRow::new("account-delete-row")
                    .title(m::settings_account_delete_row())
                    .description(m::settings_account_delete_desc())
                    .control(
                        Button::new("account-delete-button")
                            .variant(Variant::Danger)
                            .size(Size::Sm)
                            .icon(IconName::TrashCan)
                            .label(m::settings_account_delete_button())
                            .theme(theme)
                            .on_click(move |_, window, cx| {
                                let _ = this.update(cx, |this, cx| this.launch_delete(window, cx));
                            }),
                    )
                    .theme(theme),
            )
            .into_any_element()
    }
}

impl Render for Account {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let account_id = self.ctx.account_id.clone();
        let resource = membership(cx, &account_id);
        let billing = billing(cx, &account_id);
        let head: AnyElement = match (resource.data(), resource.error()) {
            (Some(ws), _) => {
                let mut blocks = vec![self.plan_card(ws, billing.as_ref(), theme, cx)];
                let code = billing.as_ref().and_then(|b| b.plan_code.clone());
                let owner = ws.is_owner(&account_id);
                if code == Some(PlanCode::Free) {
                    blocks.push(self.start_family(owner, theme, cx));
                } else if ws.workspace.kind != WorkspaceType::Personal {
                    blocks.push(self.membership_card(ws, billing.as_ref(), theme, cx));
                    if billing.as_ref().is_some_and(Billing::is_free_family) {
                        let upgrade = self.ctx.upgrade.clone();
                        blocks.push(
                            UpgradeNudge::new(
                                "account-nudge-family",
                                m::settings_account_nudge_family_title(),
                                m::settings_account_nudge_family_desc(),
                            )
                            .theme(theme)
                            .on_click(move |_, _, cx| upgrade(cx))
                            .into_any_element(),
                        );
                    }
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GROUP_GAP * 0.5))
                    .children(blocks)
                    .into_any_element()
            }
            (None, Some(err)) => {
                let label =
                    rules::workspace_error(err, || m::common_something_went_wrong().to_owned());
                let id = account_id.clone();
                SettingsCard::new("account-plan")
                    .theme(theme)
                    .child(
                        LoadState::error("account-failed", label)
                            .on_retry(move |_, _, cx| load(cx, &id))
                            .theme(theme),
                    )
                    .into_any_element()
            }
            (None, None) => SettingsCard::new("account-plan")
                .theme(theme)
                .child(
                    div()
                        .px(px(18.0))
                        .py(px(20.0))
                        .bg(theme.color(ColorToken::BgInverse))
                        .font_family(FONT_MONO.name)
                        .text_size(px(10.0 * FONT_MONO.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::BrassOnInverse))
                        .child(Text::new(
                            "loading".into(),
                            m::settings_account_loading_plan().to_uppercase().into(),
                        )),
                )
                .into_any_element(),
        };
        div()
            .id("account")
            .flex()
            .flex_col()
            .gap(px(GROUP_GAP * 0.5))
            .child(
                text(13.5, ColorToken::FgMuted, theme)
                    .child(Text::new("desc".into(), m::settings_account_desc().into())),
            )
            .child(head)
            .child(self.export_card(theme))
            .child(self.delete_card(theme, cx))
            .children(self.leaving.clone())
            .children(self.removing.clone())
    }
}

pub(crate) fn usable_domains(cx: &App, account_id: &str) -> Vec<CustomDomain> {
    custom_domains(cx, account_id)
        .into_iter()
        .filter(domains::usable)
        .collect()
}
