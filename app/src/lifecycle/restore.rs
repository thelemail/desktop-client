use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Task, Text, Window, div,
};
use thelemail_core::api::ApiError;
use thelemail_core::api::billing::{BillingInterval, PlanCode};
use thelemail_core::lifecycle::{self, Mailboxes, Offer, Payment};
use thelemail_core::register::plans::{eur, tier_name};
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthCard, HandoffCard};
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::choice::{OptionTiles, SegmentOption, Segmented, Tile};
use thelemail_ui::feedback::{Link, Note};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::LoadState;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, RADIUS_MD};
use thelemail_ui::zoom::px;

use super::parts::{self, Badge, Sev, body};
use crate::router::LifecyclePage;
use crate::settings::task;

const APP_HOST: &str = "Thelemail";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Choose,
    Confirm,
    Opening,
}

pub struct Restore {
    slot: u8,
    step: Step,
    interval: BillingInterval,
    wanted: Option<PlanCode>,
    busy: bool,
    notice: Option<String>,
    _task: Option<Task<()>>,
    _watch: Subscription,
}

fn plan_name(code: &PlanCode) -> &'static str {
    match code {
        PlanCode::Personal => m::lc_restore_plan_personal(),
        PlanCode::PersonalPlus => m::lc_restore_plan_personal_plus(),
        PlanCode::Family => m::lc_restore_plan_family(),
        PlanCode::Business => m::lc_restore_plan_business(),
        other => tier_name(other),
    }
}

fn framing(code: &PlanCode) -> Option<&'static str> {
    match code {
        PlanCode::Personal => Some(m::lc_restore_framing_personal()),
        PlanCode::PersonalPlus => Some(m::lc_restore_framing_personal_plus()),
        PlanCode::Family => Some(m::lc_restore_framing_family()),
        PlanCode::FamilyPlus => Some(m::auth_plan_family_plus_framing()),
        PlanCode::Business => Some(m::lc_restore_framing_business()),
        _ => None,
    }
}

fn icon(code: &PlanCode) -> IconName {
    match code {
        PlanCode::Family | PlanCode::FamilyPlus => IconName::UserGroup,
        PlanCode::Team | PlanCode::Business => IconName::Briefcase,
        _ => IconName::User,
    }
}

fn rows(offer: &Offer) -> [(&'static str, String); 3] {
    let mailboxes = match offer.mailboxes {
        Mailboxes::One => "1".to_owned(),
        Mailboxes::UpTo(n) => m::lc_restore_up_to(n),
        Mailboxes::PerSeat => m::lc_restore_per_seat().to_owned(),
    };
    let storage = if offer.shared_storage() {
        m::lc_restore_gb_each(offer.gb)
    } else {
        m::lc_restore_gb(offer.gb)
    };
    let domains = if offer.mailboxes == Mailboxes::PerSeat {
        m::lc_restore_up_to(offer.domains)
    } else {
        offer.domains.to_string()
    };
    [
        (m::lc_restore_row_mailboxes(), mailboxes),
        (m::lc_restore_row_storage(), storage),
        (m::lc_restore_row_custom_domains(), domains),
    ]
}

fn error_text(err: &ApiError) -> String {
    match err.status() {
        Some(402) => m::lc_restore_error_managed_elsewhere().to_owned(),
        Some(404) => m::lc_restore_error_no_payment_method().to_owned(),
        _ => err
            .body()
            .map(|b| b.message.trim())
            .filter(|message| !message.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| m::lc_restore_error_generic().to_owned()),
    }
}

impl Restore {
    pub fn new(slot: u8, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            slot,
            step: Step::Choose,
            interval: BillingInterval::Year,
            wanted: None,
            busy: false,
            notice: None,
            _task: None,
            _watch: super::watch(slot, cx),
        }
    }

    fn offers(&self, cx: &Context<Self>) -> Option<Vec<Offer>> {
        let id = super::account_id(self.slot, cx)?;
        let kind = super::membership(&id, cx)?.workspace.kind;
        super::core(cx)
            .account()
            .catalog()
            .data()
            .map(|catalog| lifecycle::offers(catalog, &kind))
    }

    fn chosen(&self, offers: &[Offer], stored: u64, cx: &Context<Self>) -> Option<usize> {
        let id = super::account_id(self.slot, cx).unwrap_or_default();
        let previous = super::subscription(&id, cx).and_then(|s| s.plan_code);
        lifecycle::pick(offers, self.wanted.as_ref().or(previous.as_ref()), stored)
    }

    fn reload(&self, cx: &mut Context<Self>) {
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        let core = super::core(cx);
        cx.global::<crate::services::Services>()
            .runtime()
            .spawn(async move { thelemail_core::account::load_billing(&core, &id).await });
    }

    fn pay(&mut self, offer: Offer, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(id) = super::account_id(self.slot, cx) else {
            return;
        };
        self.busy = true;
        self.notice = None;
        self.step = Step::Opening;
        cx.notify();
        let core = super::core(cx);
        let slot = self.slot;
        let interval = self.interval.clone();
        self._task = Some(task::run_in(
            window,
            cx,
            async move {
                let paid = lifecycle::pay(&core, &id, u32::from(slot), &offer, &interval).await;
                if matches!(paid, Ok(Payment::Entitled)) {
                    super::refresh(&core, &id).await;
                }
                paid
            },
            move |this, result, _, cx| {
                this.busy = false;
                match result {
                    Ok(Payment::Entitled) => super::inbox(slot, cx),
                    Ok(Payment::Open(url)) => match thelemail_core::shell::open_external(&url) {
                        Ok(()) => super::replace(slot, LifecyclePage::BillingReturn, cx),
                        Err(err) => {
                            tracing::warn!("lifecycle: could not open checkout: {err}");
                            this.step = Step::Confirm;
                            this.notice = Some(m::lc_restore_error_generic().to_owned());
                        }
                    },
                    Err(err) => {
                        this.step = Step::Confirm;
                        if !super::declined(&err) {
                            tracing::warn!("lifecycle: restore failed: {err}");
                            this.notice = Some(error_text(&err));
                        }
                    }
                }
                cx.notify();
            },
        ));
    }

    fn period(&self) -> &'static str {
        match self.interval {
            BillingInterval::Month => m::lc_restore_period_month(),
            _ => m::lc_restore_period_year(),
        }
    }

    fn choose(
        &self,
        offers: Vec<Offer>,
        picked: Option<usize>,
        stored: u64,
        previous: Option<PlanCode>,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let period = self.period();
        let interval = self.interval.clone();
        let this = cx.weak_entity();
        let stored_note = (stored > 0).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .px(px(15.0))
                .py(px(12.0))
                .rounded(px(RADIUS_MD))
                .bg(theme.color(ColorToken::Pine100))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_none()
                        .size(px(36.0))
                        .rounded(px(6.0))
                        .bg(theme.color(ColorToken::Surface))
                        .child(
                            Icon::hidden(IconName::Database)
                                .size(18.0)
                                .color(theme.color(ColorToken::Pine700)),
                        ),
                )
                .child(
                    body(13.0, ColorToken::Fg, theme)
                        .flex_1()
                        .child(parts::rich(
                            "stored",
                            &m::lc_restore_stored(lifecycle::stored_gb(stored)),
                            theme,
                        )),
                )
        });
        let switch = {
            let this = this.clone();
            Segmented::new(
                "lc-restore-period",
                vec![
                    SegmentOption::new("year", m::lc_restore_period_annual()),
                    SegmentOption::new("month", m::lc_restore_period_monthly()),
                ],
            )
            .value(Some(interval.as_str().to_owned()))
            .label(m::lc_restore_period_label())
            .theme(theme)
            .on_change(move |value, _, cx| {
                let interval = BillingInterval::from(value.to_string());
                this.update(cx, |this, cx| {
                    this.interval = interval;
                    cx.notify();
                })
                .ok();
            })
        };
        let tiles = offers
            .iter()
            .map(|offer| {
                let mut tile = Tile::new(offer.code.as_str().to_owned(), plan_name(&offer.code))
                    .icon(icon(&offer.code))
                    .disabled(offer.locked(stored));
                if let Some(text) = framing(&offer.code) {
                    tile = tile.description(text);
                }
                if previous.as_ref() == Some(&offer.code) {
                    tile = tile.badge(m::lc_restore_badge_your_plan());
                }
                tile
            })
            .collect();
        let bodies = offers.clone();
        let picker = {
            let this = this.clone();
            OptionTiles::new("lc-restore-plans", tiles)
                .columns(2)
                .value(picked.map(|i| offers[i].code.as_str().to_owned()))
                .theme(theme)
                .body(move |value, _, _, _| {
                    let Some(offer) = bodies.iter().find(|o| o.code.as_str() == value.as_ref())
                    else {
                        return div().into_any_element();
                    };
                    tile_body(offer, &interval, period, stored, theme)
                })
                .on_change(move |value, _, cx| {
                    let code = PlanCode::from(value.to_string());
                    this.update(cx, |this, cx| {
                        this.wanted = Some(code);
                        cx.notify();
                    })
                    .ok();
                })
        };
        let slot = self.slot;
        let next = picked.map(|i| {
            let offer = &offers[i];
            m::lc_restore_continue(
                plan_name(&offer.code),
                eur(offer.price(&self.interval)),
                period,
            )
        });
        let actions = parts::button_row(vec![
            Button::new("lc-restore-back")
                .variant(Variant::Neutral)
                .size(Size::Lg)
                .icon(IconName::ArrowLeft)
                .accessibility_label(m::common_back())
                .theme(theme)
                .on_click(move |_, _, cx| super::inbox(slot, cx))
                .into_any_element(),
            div()
                .flex_1()
                .child(
                    Button::new("lc-restore-continue")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(SharedString::from(next.unwrap_or_default()))
                        .trailing(IconName::ArrowRight)
                        .disabled(picked.is_none())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                this.step = Step::Confirm;
                                cx.notify();
                            })
                            .ok();
                        }),
                )
                .into_any_element(),
        ]);
        AuthCard::new("lc-restore-choose", m::lc_restore_choose_title())
            .eyebrow(m::lc_restore_eyebrow())
            .lede(m::lc_restore_choose_intro())
            .wide()
            .theme(theme)
            .children(stored_note)
            .child(div().flex().justify_center().child(switch))
            .child(picker)
            .child(actions)
            .child(parts::legal(m::lc_restore_legal(), theme))
            .into_any_element()
    }

    fn confirm(
        &self,
        offer: Offer,
        stored: u64,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let period = self.period();
        let price = eur(offer.price(&self.interval));
        let code = offer.code.clone();
        let billed = match self.interval {
            BillingInterval::Month if stored > 0 => {
                m::lc_restore_billed_monthly(lifecycle::stored_gb(stored))
            }
            BillingInterval::Month => m::auth_payment_billed_monthly().to_owned(),
            _ if stored > 0 => m::lc_restore_billed_yearly(lifecycle::stored_gb(stored)),
            _ => m::auth_payment_billed_yearly().to_owned(),
        };
        let this = cx.weak_entity();
        let change = {
            let this = this.clone();
            Link::new("lc-restore-change", m::lc_restore_change())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.step = Step::Choose;
                        cx.notify();
                    })
                    .ok();
                })
        };
        let right = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.0))
            .child(parts::price(
                m::lc_restore_price_period(&price, period),
                theme,
            ))
            .child(change)
            .into_any_element();
        let back = this.clone();
        let actions = parts::button_row(vec![
            Button::new("lc-restore-confirm-back")
                .variant(Variant::Neutral)
                .size(Size::Lg)
                .icon(IconName::ArrowLeft)
                .accessibility_label(m::common_back())
                .disabled(self.busy)
                .theme(theme)
                .on_click(move |_, _, cx| {
                    back.update(cx, |this, cx| {
                        this.step = Step::Choose;
                        cx.notify();
                    })
                    .ok();
                })
                .into_any_element(),
            div()
                .flex_1()
                .child(
                    Button::new("lc-restore-pay")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .icon(IconName::RotateLeft)
                        .label(m::lc_restore_pay(&price))
                        .busy(self.busy)
                        .busy_label(m::lc_restore_busy())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            let offer = offer.clone();
                            this.update(cx, |this, cx| this.pay(offer, window, cx)).ok();
                        }),
                )
                .into_any_element(),
        ]);
        AuthCard::new("lc-restore-confirm", m::lc_restore_confirm_title())
            .eyebrow(m::lc_restore_eyebrow())
            .theme(theme)
            .child(parts::summary(
                "plan",
                icon(&code),
                m::lc_restore_plan_name(plan_name(&code)),
                billed,
                Some(right),
                theme,
            ))
            .child(parts::summary(
                "checkout",
                IconName::CreditCard,
                m::lc_restore_checkout_title(),
                m::lc_restore_checkout_detail(),
                None,
                theme,
            ))
            .when_some(self.notice.clone(), |card, notice| {
                card.child(
                    Note::error("lc-restore-notice")
                        .theme(theme)
                        .child(Text::new("text".into(), notice.into())),
                )
            })
            .child(actions)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        Icon::hidden(IconName::Bolt)
                            .size(14.0)
                            .color(theme.color(ColorToken::FgFaint)),
                    )
                    .child(
                        body(12.0, ColorToken::FgMuted, theme)
                            .child(Text::new("instant".into(), m::lc_restore_instant().into())),
                    ),
            )
            .into_any_element()
    }
}

fn tile_body(
    offer: &Offer,
    interval: &BillingInterval,
    period: &'static str,
    stored: u64,
    theme: Theme,
) -> AnyElement {
    let price = div()
        .flex()
        .items_baseline()
        .gap(px(6.0))
        .child(
            body(20.0, ColorToken::FgStrong, theme)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Text::new("price".into(), eur(offer.price(interval)).into())),
        )
        .child(
            div()
                .font_family(FONT_MONO.name)
                .text_size(px(11.5 * FONT_MONO.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    "per".into(),
                    m::lc_restore_per_period(period).into(),
                )),
        );
    let rows =
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .children(rows(offer).into_iter().enumerate().map(|(i, (k, v))| {
                div()
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        body(12.5, ColorToken::FgMuted, theme)
                            .child(Text::new(("row-key", i).into(), k.into())),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(12.0 * FONT_MONO.size_adjust))
                            .text_color(theme.color(ColorToken::Fg))
                            .child(Text::new(("row-value", i).into(), v.into())),
                    )
            }));
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .pt(px(6.0))
        .child(price)
        .child(rows)
        .when(offer.locked(stored), |el| {
            el.child(parts::lock_note(
                m::lc_restore_lock_note(lifecycle::stored_gb(stored), offer.gb),
                theme,
            ))
        })
        .into_any_element()
}

impl Render for Restore {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let slot = self.slot;
        let id = super::account_id(slot, cx).unwrap_or_default();
        let sub = super::subscription(&id, cx);
        let billed = super::core(cx).account().subscription(&id).is_loaded();
        let stored = sub.as_ref().and_then(|s| s.storage_bytes_used);
        let previous = sub.and_then(|s| s.plan_code);
        let catalog = super::core(cx).account().catalog();
        let card = match (self.step, self.offers(cx)) {
            (Step::Opening, _) => HandoffCard::new(
                "lc-restore-handoff",
                m::handoff_checkout_title(),
                m::desktop_checkout_lede(),
            )
            .route(APP_HOST, m::handoff_checkout_host())
            .theme(theme)
            .into_any_element(),
            (step, Some(offers)) if !offers.is_empty() && billed => {
                let stored = stored.unwrap_or_default();
                let picked = self.chosen(&offers, stored, cx);
                match (step, picked) {
                    (Step::Confirm, Some(i)) => self.confirm(offers[i].clone(), stored, theme, cx),
                    _ => self.choose(offers, picked, stored, previous, theme, cx),
                }
            }
            _ => {
                let failed = catalog.error().is_some()
                    || super::core(cx)
                        .account()
                        .subscription(&id)
                        .error()
                        .is_some();
                let this = cx.weak_entity();
                let state = if failed {
                    LoadState::error("lc-restore-failed", m::common_something_went_wrong())
                        .on_retry(move |_, _, cx| {
                            this.update(cx, |this, cx| this.reload(cx)).ok();
                        })
                } else {
                    LoadState::loading("lc-restore-loading", m::common_loading())
                };
                AuthCard::new("lc-restore-wait", m::lc_restore_choose_title())
                    .eyebrow(m::lc_restore_eyebrow())
                    .theme(theme)
                    .child(state.theme(theme))
                    .into_any_element()
            }
        };
        parts::frame(
            theme,
            Some(Badge {
                label: m::lc_badge_restore(),
                sev: Sev::Plain,
            }),
            Some(slot),
            card,
            cx,
        )
    }
}
