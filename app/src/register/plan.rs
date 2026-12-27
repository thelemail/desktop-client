use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, Text, div,
    relative,
};
use thelemail_core::api::billing::{Plan, PlanCatalog};
use thelemail_core::register::plans::{
    MAX_SEATS, MIN_SEATS, Period, Product, Selection, eur, per_month_cents, per_period,
    price_cents, saving_percent, tier_badge, tier_framing, tier_name, tier_rows, total_cents,
};
use thelemail_i18n::m;
use thelemail_ui::auth::{AuthCard, StepPills};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::{Checkbox, OptionTiles, SegmentOption, Segmented, Tile};
use thelemail_ui::feedback::{Fine, Link, Note, Status, Tone};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::rich::Spans;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS, RADIUS_CONTROL, RADIUS_PILL};
use thelemail_ui::zoom::px;

use super::Register;
use super::cards::{open_legal, row};

const PILL_COUNT: usize = 4;
const PLAN_STEP: usize = 2;
const PAYMENT_STEP: usize = 3;
const PRODUCT_COLUMNS: usize = 3;
const TIER_COLUMNS: usize = 2;
const SMALL: f32 = 12.0;
const ROW_TEXT: f32 = 12.5;
const PRICE: f32 = 32.0;
const PANEL_RADIUS: f32 = 10.0;

fn product_icon(product: Product) -> IconName {
    match product {
        Product::Personal => IconName::Profile,
        Product::Family => IconName::People,
        Product::Business => IconName::Briefcase,
    }
}

fn small(theme: &Theme, mono: bool) -> gpui_kit::Div {
    let font = if mono { FONT_MONO } else { FONT_SANS };
    div()
        .font_family(font.name)
        .text_size(px(SMALL * font.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
}

fn charge_note(plan: &Plan, product: Product, period: Period) -> String {
    match period {
        Period::Month => m::auth_plan_charge_monthly().to_owned(),
        Period::Year if product.per_mailbox() => {
            m::auth_plan_charge_yearly_per_mailbox(eur(plan.yearly_amount_cents))
        }
        Period::Year => m::auth_plan_charge_yearly(eur(plan.yearly_amount_cents)),
    }
}

fn saving_note(plan: &Plan, product: Product) -> String {
    let price = eur(plan.yearly_amount_cents);
    let percent = saving_percent(plan);
    if product.per_mailbox() {
        m::auth_plan_saving_per_mailbox(price, percent)
    } else {
        m::auth_plan_saving(price, percent)
    }
}

fn tier_body(
    plan: &Plan,
    selection: &Selection,
    selected: bool,
    theme: &Theme,
) -> impl IntoElement {
    let product = selection.product;
    let framing = tier_framing(&plan.code);
    let per = if product.per_mailbox() {
        m::auth_plan_per_mailbox_month()
    } else {
        m::auth_plan_per_month()
    };
    let mut body = div()
        .flex()
        .flex_col()
        .child(
            div()
                .min_h(px(18.0))
                .mt(px(2.0))
                .font_family(FONT_SANS.name)
                .italic()
                .text_size(px(13.0 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(match framing {
                    Some(framing) => Text::new("framing".into(), framing.into()).into_any_element(),
                    None => "\u{a0}".into_any_element(),
                }),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(7.0))
                .mt(px(10.0))
                .child(
                    div()
                        .font_family(FONT_SANS.name)
                        .text_size(px(PRICE * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(relative(1.0))
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(Text::new(
                            "price".into(),
                            eur(per_month_cents(plan, selection.period)).into(),
                        )),
                )
                .child(
                    small(theme, true)
                        .whitespace_nowrap()
                        .child(Text::new("per".into(), per.into())),
                ),
        )
        .child(small(theme, true).mt(px(5.0)).child(Text::new(
            "charge".into(),
            charge_note(plan, product, selection.period).into(),
        )));
    if selection.period == Period::Month {
        body = body.child(
            small(theme, true)
                .mt(px(3.0))
                .text_color(theme.color(ColorToken::Pine700))
                .child(Text::new(
                    "saving".into(),
                    saving_note(plan, product).into(),
                )),
        );
    }
    if product.per_mailbox() {
        let total = price_cents(plan, selection.period) * i64::from(selection.seats);
        let (bg, ink) = if selected {
            (ColorToken::Pine100, ColorToken::Pine700)
        } else {
            (ColorToken::BgSunken, ColorToken::FgMuted)
        };
        body = body.child(
            div().flex().child(
                small(theme, true)
                    .mt(px(7.0))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(theme.color(bg))
                    .text_color(theme.color(ink))
                    .when(selected, |el| el.font_weight(FontWeight::SEMIBOLD))
                    .whitespace_nowrap()
                    .child(Text::new(
                        "seats-total".into(),
                        m::auth_plan_seats_total(
                            u64::from(selection.seats),
                            per_period(total, selection.period),
                        )
                        .into(),
                    )),
            ),
        );
    }
    let rows = tier_rows(plan)
        .into_iter()
        .enumerate()
        .map(|(i, (key, value))| {
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .py(px(6.5))
                .border_t_1()
                .border_color(theme.color(ColorToken::Border))
                .font_family(FONT_SANS.name)
                .text_size(px(ROW_TEXT * FONT_SANS.size_adjust))
                .child(
                    div()
                        .min_w_0()
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(("row-key", i).into(), key.into())),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(FONT_MONO.name)
                        .text_size(px(SMALL * FONT_MONO.size_adjust))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .whitespace_nowrap()
                        .child(Text::new(("row-value", i).into(), value.into())),
                )
        });
    body.child(div().flex().flex_col().mt(px(14.0)).children(rows))
}

fn from_price(catalog: &PlanCatalog, product: Product, period: Period) -> Option<String> {
    let first = catalog.plan(&product.tiers()[0])?;
    let price = eur(per_month_cents(first, period));
    Some(if product.per_mailbox() {
        m::auth_plan_from_per_mailbox(price)
    } else {
        m::auth_plan_from(price)
    })
}

fn chosen<'a>(catalog: &'a PlanCatalog, selection: &Selection) -> Option<&'a Plan> {
    catalog.plan(selection.tier.as_ref()?)
}

impl Register {
    pub(super) fn plan_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let selection = self.selection.clone();
        let product = selection.product;
        let card = AuthCard::new("register-plan-card", m::auth_plan_heading())
            .wide()
            .lede(product.tagline())
            .theme(theme)
            .child(StepPills::new("register-pills", PILL_COUNT, PLAN_STEP).theme(theme));
        let Some(catalog) = self.catalog.clone() else {
            return card
                .child(
                    Status::new("register-plan-loading")
                        .tone(Tone::Busy)
                        .text(m::common_loading())
                        .theme(theme),
                )
                .into_any_element();
        };
        let products = {
            let this = this.clone();
            let catalog = catalog.clone();
            let period = selection.period;
            let tiles = Product::ALL
                .into_iter()
                .map(|p| {
                    let tile = Tile::new(p.key(), p.name()).icon(product_icon(p));
                    match p.badge() {
                        Some(badge) => tile.badge(badge),
                        None => tile,
                    }
                })
                .collect();
            OptionTiles::new("register-products", tiles)
                .columns(PRODUCT_COLUMNS)
                .label(m::auth_plan_product_group())
                .value(Some(product.key()))
                .theme(theme)
                .body(move |value, _, _, _| {
                    let found = Product::ALL.into_iter().find(|p| p.key() == value.as_ref());
                    small(&theme, true)
                        .text_size(px(11.5 * FONT_MONO.size_adjust))
                        .whitespace_nowrap()
                        .children(
                            found
                                .and_then(|p| from_price(&catalog, p, period))
                                .map(|price| Text::new("from".into(), price.into())),
                        )
                        .into_any_element()
                })
                .on_change(move |value, _, cx| {
                    if let Some(p) = Product::ALL.into_iter().find(|p| p.key() == value.as_ref()) {
                        this.update(cx, |this, cx| this.pick_product(p, cx)).ok();
                    }
                })
        };
        let period = {
            let this = this.clone();
            Segmented::new(
                "register-period",
                vec![
                    SegmentOption::new("year", m::auth_plan_period_annual()),
                    SegmentOption::new("month", m::auth_plan_period_monthly()),
                ],
            )
            .value(Some(match selection.period {
                Period::Year => "year",
                Period::Month => "month",
            }))
            .label(m::auth_plan_period_group())
            .theme(theme)
            .on_change(move |value, _, cx| {
                let period = if value.as_ref() == "month" {
                    Period::Month
                } else {
                    Period::Year
                };
                this.update(cx, |this, cx| this.pick_period(period, cx))
                    .ok();
            })
        };
        let seats = product.per_mailbox().then(|| {
            let fewer = this.clone();
            let more = this.clone();
            let count = selection.seats;
            div()
                .flex()
                .items_center()
                .gap(px(14.0))
                .py(px(9.0))
                .px(px(14.0))
                .rounded(px(PANEL_RADIUS))
                .border_1()
                .border_color(theme.color(ColorToken::BorderStrong))
                .bg(theme.color(ColorToken::BgRaised))
                .font_family(FONT_SANS.name)
                .child(
                    div()
                        .text_size(px(13.0 * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::Fg))
                        .child(Text::new(
                            "seats-label".into(),
                            m::auth_plan_seats_label().into(),
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.0))
                        .child(
                            Button::new("register-seats-fewer")
                                .size(Size::IconSm)
                                .icon(IconName::Remove)
                                .accessibility_label(m::auth_plan_seats_fewer())
                                .disabled(count <= MIN_SEATS)
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    fewer
                                        .update(cx, |this, cx| {
                                            this.set_seats(this.selection.seats - 1, cx)
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            div()
                                .min_w(px(36.0))
                                .text_center()
                                .font_family(FONT_MONO.name)
                                .text_size(px(15.0 * FONT_MONO.size_adjust))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.color(ColorToken::FgStrong))
                                .child(Text::new("seats-count".into(), count.to_string().into())),
                        )
                        .child(
                            Button::new("register-seats-more")
                                .size(Size::IconSm)
                                .icon(IconName::Add)
                                .accessibility_label(m::auth_plan_seats_more())
                                .disabled(count >= MAX_SEATS)
                                .theme(theme)
                                .on_click(move |_, _, cx| {
                                    more.update(cx, |this, cx| {
                                        this.set_seats(this.selection.seats + 1, cx)
                                    })
                                    .ok();
                                }),
                        ),
                )
                .child(
                    div()
                        .ml_auto()
                        .text_right()
                        .text_size(px(SMALL * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "seats-note".into(),
                            m::auth_plan_seats_note(MIN_SEATS).into(),
                        )),
                )
        });
        let tiers = {
            let this = this.clone();
            let catalog = catalog.clone();
            let selection = selection.clone();
            let tiles = product
                .tiers()
                .into_iter()
                .map(|code| {
                    let tile = Tile::new(code.as_str().to_owned(), tier_name(&code));
                    match tier_badge(&code) {
                        Some(badge) => tile.badge(badge),
                        None => tile,
                    }
                })
                .collect();
            OptionTiles::new("register-tiers", tiles)
                .columns(TIER_COLUMNS)
                .label(m::auth_plan_tier_group())
                .value(selection.tier.as_ref().map(|t| t.as_str().to_owned()))
                .theme(theme)
                .body(move |value, selected, _, _| {
                    let code = thelemail_core::api::billing::PlanCode::from(value.to_string());
                    match catalog.plan(&code) {
                        Some(plan) => {
                            tier_body(plan, &selection, selected, &theme).into_any_element()
                        }
                        None => div().into_any_element(),
                    }
                })
                .on_change(move |value, _, cx| {
                    this.update(cx, |this, cx| this.pick_tier(&value, cx)).ok();
                })
        };
        let both = div()
            .flex()
            .items_start()
            .gap(px(9.0))
            .mx(px(2.0))
            .font_family(FONT_SANS.name)
            .text_size(px(SMALL * FONT_SANS.size_adjust))
            .line_height(relative(1.6))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(
                div().flex_none().mt(px(2.0)).child(
                    Icon::hidden(IconName::Privacy)
                        .size(15.0)
                        .color(ColorToken::Pine600),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Text::new("both".into(), product.both_line().into())),
            );
        let tier = chosen(&catalog, &selection);
        let cta: SharedString = match tier {
            Some(plan) => m::auth_plan_cta(
                m::auth_plan_cta_continue_payment(),
                tier_name(&plan.code),
                per_period(total_cents(plan, &selection), selection.period),
            )
            .into(),
            None => m::auth_plan_select_to_continue().into(),
        };
        let back = this.clone();
        let next = this.clone();
        let free = this.clone();
        let actions = div()
            .flex()
            .gap(px(10.0))
            .child(
                Button::new("register-plan-back")
                    .size(Size::IconLg)
                    .icon(IconName::Back)
                    .accessibility_label(m::common_back())
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        back.update(cx, |this, cx| this.back_to_details(cx)).ok();
                    }),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Button::new("register-plan-next")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .label(cta)
                        .when(tier.is_some(), |b| b.trailing(IconName::Right))
                        .disabled(tier.is_none())
                        .theme(theme)
                        .on_click(move |_, _, cx| {
                            next.update(cx, |this, cx| this.open_payment(cx)).ok();
                        }),
                ),
            );
        let legal = match selection.period {
            Period::Month => m::auth_plan_legal_monthly(),
            Period::Year => m::auth_plan_legal_annual(),
        };
        card.child(products)
            .child(div().flex().justify_center().child(period))
            .children(seats)
            .child(tiers)
            .child(both)
            .child(actions)
            .child(
                Fine::new()
                    .center()
                    .theme(theme)
                    .child(Text::new("legal".into(), legal.into())),
            )
            .child(
                row(&theme).child(Spans::new(&m::auth_register_free_foot()).interactive(
                    "register-free-foot",
                    &theme,
                    move |_, window, cx| {
                        free.update(cx, |this, cx| this.choose_free(window, cx))
                            .ok();
                    },
                )),
            )
            .into_any_element()
    }

    pub(super) fn payment_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let address = self.address(cx);
        let selection = &self.selection;
        let product = selection.product;
        let plan = self
            .catalog
            .as_ref()
            .and_then(|catalog| chosen(catalog, selection));
        let total = plan.map_or(0, |plan| total_cents(plan, selection));
        let name = selection.tier.as_ref().map_or(product.name(), tier_name);
        let sub = match (product.per_mailbox(), selection.period) {
            (true, Period::Month) => m::auth_payment_seats_monthly(u64::from(selection.seats)),
            (true, Period::Year) => m::auth_payment_seats_yearly(u64::from(selection.seats)),
            (false, Period::Month) => m::auth_payment_billed_monthly().to_owned(),
            (false, Period::Year) => m::auth_payment_billed_yearly().to_owned(),
        };
        let change = this.clone();
        let summary = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .py(px(13.0))
            .px(px(15.0))
            .rounded(px(PANEL_RADIUS))
            .border_1()
            .border_color(theme.color(ColorToken::BorderStrong))
            .bg(theme.color(ColorToken::BgRaised))
            .font_family(FONT_SANS.name)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(36.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(theme.color(ColorToken::Pine100))
                    .child(
                        Icon::hidden(product_icon(product))
                            .size(17.0)
                            .color(ColorToken::Pine700),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(13.5 * FONT_SANS.size_adjust))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color(ColorToken::FgStrong))
                            .child(Text::new(
                                "plan".into(),
                                m::auth_payment_plan_name(name).into(),
                            )),
                    )
                    .child(
                        small(&theme, false)
                            .whitespace_nowrap()
                            .child(Text::new("billed".into(), sub.into())),
                    ),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(1.0))
                    .child(
                        div()
                            .font_family(FONT_MONO.name)
                            .text_size(px(13.5 * FONT_MONO.size_adjust))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.color(ColorToken::FgStrong))
                            .whitespace_nowrap()
                            .child(Text::new(
                                "total".into(),
                                per_period(total, selection.period).into(),
                            )),
                    )
                    .child(
                        Link::new("register-payment-change", m::auth_payment_change())
                            .disabled(self.submitting)
                            .theme(theme)
                            .on_click(move |_, _, cx| {
                                change.update(cx, |this, cx| this.open_plan(cx)).ok();
                            }),
                    ),
            );
        let method = |key: &'static str, icon: IconName, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .py(px(4.0))
                .px(px(10.0))
                .rounded(px(RADIUS_PILL))
                .border_1()
                .border_color(theme.color(ColorToken::Border))
                .bg(theme.color(ColorToken::Bg))
                .child(Icon::hidden(icon).size(15.0).color(ColorToken::FgMuted))
                .child(Text::new(key.into(), label.into()))
        };
        let handoff = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .p(px(16.0))
            .rounded(px(RADIUS_CONTROL))
            .border_1()
            .border_color(theme.color(ColorToken::BorderStrong))
            .bg(theme.color(ColorToken::BgRaised))
            .font_family(FONT_SANS.name)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .text_size(px(13.0 * FONT_SANS.size_adjust))
                    .line_height(relative(1.5))
                    .text_color(theme.color(ColorToken::Fg))
                    .child(
                        div().flex_none().mt(px(2.0)).child(
                            Icon::hidden(IconName::Privacy)
                                .size(15.0)
                                .color(ColorToken::Pine700),
                        ),
                    )
                    .child(div().flex_1().min_w_0().child(Text::new(
                        "handoff".into(),
                        m::auth_payment_handoff().into(),
                    ))),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .text_size(px(SMALL * FONT_SANS.size_adjust))
                    .text_color(theme.color(ColorToken::FgMuted))
                    .child(method(
                        "card",
                        IconName::Billing,
                        m::auth_payment_method_card(),
                    ))
                    .child(method(
                        "sepa",
                        IconName::Bank,
                        m::auth_payment_method_sepa(),
                    )),
            );
        let accept = {
            let this = this.clone();
            Checkbox::new("register-accept")
                .checked(self.accepted)
                .label_content(
                    m::auth_payment_accept_terms().plain(),
                    Spans::new(&m::auth_payment_accept_terms()).interactive(
                        "register-accept-text",
                        &theme,
                        |tag, _, cx| open_legal(tag, cx),
                    ),
                )
                .disabled(self.submitting)
                .theme(theme)
                .on_change(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.accepted = !this.accepted;
                        cx.notify();
                    })
                    .ok();
                })
        };
        let back = this.clone();
        let pay = this.clone();
        let actions = div()
            .flex()
            .gap(px(10.0))
            .child(
                Button::new("register-payment-back")
                    .size(Size::IconLg)
                    .icon(IconName::Back)
                    .accessibility_label(m::common_back())
                    .disabled(self.submitting)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        back.update(cx, |this, cx| this.open_plan(cx)).ok();
                    }),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Button::new("register-pay")
                        .primary()
                        .size(Size::Lg)
                        .block()
                        .icon(IconName::Secure)
                        .label(m::auth_payment_pay(eur(total)))
                        .busy(self.submitting)
                        .busy_label(m::auth_preparing_checkout())
                        .disabled(!self.accepted || plan.is_none())
                        .theme(theme)
                        .on_click(move |_, window, cx| {
                            pay.update(cx, |this, cx| this.pay(window, cx)).ok();
                        }),
                ),
            );
        let note = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .font_family(FONT_MONO.name)
            .text_size(px(SMALL * FONT_MONO.size_adjust))
            .text_color(theme.color(ColorToken::FgMuted))
            .child(
                div().flex_none().child(
                    Icon::hidden(IconName::Secure)
                        .size(14.0)
                        .color(ColorToken::FgFaint),
                ),
            )
            .child(div().min_w_0().child(Text::new(
                "card-note".into(),
                m::auth_payment_card_note().into(),
            )));
        let renews = match selection.period {
            Period::Month => m::auth_payment_renews_monthly(),
            Period::Year => m::auth_payment_renews_yearly(),
        };
        AuthCard::new("register-payment-card", m::auth_payment_heading())
            .lede_content(Spans::new(&m::auth_payment_for(&address)).text("lede", &theme))
            .theme(theme)
            .child(StepPills::new("register-pills", PILL_COUNT, PAYMENT_STEP).theme(theme))
            .child(summary)
            .child(handoff)
            .when_some(self.error.clone(), |card, error| {
                card.child(
                    Note::error("register-payment-error")
                        .theme(theme)
                        .child(Text::new("text".into(), error)),
                )
            })
            .child(accept)
            .child(actions)
            .child(note)
            .child(
                Fine::new()
                    .center()
                    .theme(theme)
                    .child(Text::new("renews".into(), renews.into())),
            )
            .into_any_element()
    }
}
