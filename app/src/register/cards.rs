use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Text, Window, div, relative,
};
use thelemail_core::password::{self, Confirmation, Requirements};
use thelemail_core::register::plans::{Product, per_period, tier_name, total_cents};
use thelemail_i18n::m;
use thelemail_ui::auth::{
    AuthCard, DoneMark, PRIVACY_URL, PasswordChecks, StepPills, TERMS_URL, WorkSteps,
};
use thelemail_ui::button::{Button, Size};
use thelemail_ui::choice::{Checkbox, Chip, ChipRow};
use thelemail_ui::feedback::{Fine, Link, Note, Status, Tone};
use thelemail_ui::field::{FieldLabel, FieldSize, TextField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::load_state::indicator;
use thelemail_ui::motion::unfold;
use thelemail_ui::rich::Spans;
use thelemail_ui::state::INDICATOR_MIN;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

use super::{Check, Register};
use crate::recover::strength_label;

const ROW_FONT: f32 = 14.0;
const SPLIT_GAP: f32 = 40.0;
const SIDE_WIDTH: f32 = 300.0;
const SIDE_MIN_VIEWPORT: f32 = 900.0;
const SIDE_GAP: f32 = 24.0;
const SIDE_PAD_Y: f32 = 40.0;
const SIDE_TITLE: f32 = 22.0;
const SIDE_PRICE: f32 = 32.0;
const SIDE_ITEM: f32 = 14.5;
const SIDE_ICON: f32 = 15.0;

pub(crate) fn row(theme: &Theme) -> gpui_kit::Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .font_family(FONT_SANS.name)
        .text_size(px(ROW_FONT * FONT_SANS.size_adjust))
        .text_color(theme.color(ColorToken::FgMuted))
}

pub(crate) fn open_legal(tag: &'static str, cx: &mut gpui_kit::App) {
    match tag {
        "terms" => cx.open_url(TERMS_URL),
        "privacy" => cx.open_url(PRIVACY_URL),
        _ => {}
    }
}

pub(super) fn domains_line(domains: &[String]) -> String {
    match domains {
        [] => String::new(),
        [only] => only.clone(),
        [head @ .., last] => format!("{} & {last}", head.join(", ")),
    }
}

impl Register {
    pub(super) fn address_card(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let domain = self.domain.clone().unwrap_or_default();
        let address = self.address(cx);
        let audience = if self.paid {
            self.selection.product
        } else {
            Product::Personal
        };
        let heading = match audience {
            Product::Family => m::auth_register_heading_family(),
            Product::Business => m::auth_register_heading_business(),
            Product::Personal => m::auth_register_heading_personal(),
        };
        let lede: AnyElement = match audience {
            Product::Family => Spans::new(&m::auth_register_lede_family(&domain))
                .text("lede", &theme)
                .into_any_element(),
            Product::Business => Spans::new(&m::auth_register_lede_business(&domain))
                .text("lede", &theme)
                .into_any_element(),
            Product::Personal => {
                Text::new("lede".into(), m::auth_register_address_sub().into()).into_any_element()
            }
        };
        let checking = indicator(
            "register-handle-checking".into(),
            self.check == Check::Checking,
            self.checked.clone(),
            INDICATOR_MIN,
            window,
            cx,
        );
        let tone = match self.check {
            Check::Invalid | Check::Taken => Tone::Bad,
            _ if checking => Tone::Busy,
            Check::Available => Tone::Ok,
            _ => Tone::Hint,
        };
        let status = Status::new("register-handle-status")
            .tone(tone)
            .theme(theme);
        let status = match self.check {
            Check::Invalid => status.text(m::auth_s_handle_invalid()),
            Check::Taken if !self.suggestions.is_empty() => {
                status.text(m::auth_register_handle_taken_pick(&address))
            }
            Check::Taken => status.text(m::auth_s_handle_taken(&address)),
            _ if checking => status.text(m::auth_register_handle_checking()),
            Check::Available => status.text(m::auth_s_handle_free(&address)),
            Check::Unknown => status.rich(&m::auth_register_handle_available(&address)),
            _ => status.text(m::auth_register_handle_hint()),
        };
        let mut field = TextField::new("register-handle", &self.handle)
            .size(FieldSize::Lg)
            .mono()
            .label(m::auth_register_username_label())
            .invalid(matches!(self.check, Check::Invalid | Check::Taken))
            .theme(theme);
        if self.domain.is_some() {
            field = field.suffix(format!("@{domain}"));
        }
        let chips = {
            let mut chips = ChipRow::new("register-suggestions")
                .fade(ColorToken::Surface)
                .theme(theme);
            for (ix, handle) in self.suggestions.iter().enumerate() {
                let this = this.clone();
                let pick = handle.clone();
                chips = chips.child(
                    Chip::new(("register-suggestion", ix), format!("{handle}@{domain}"))
                        .theme(theme)
                        .on_click(move |window, cx| {
                            let pick = pick.clone();
                            this.update(cx, |this, cx| this.pick_suggestion(pick, window, cx))
                                .ok();
                        }),
                );
            }
            chips
        };
        let show_chips = self.check == Check::Taken && !self.suggestions.is_empty();
        let next = this.clone();
        let sign_in = this.clone();
        let card = AuthCard::new("register-address-card", heading)
            .lede_content(lede)
            .theme(theme)
            .child(StepPills::new("register-pills", self.pill_total(), 0).theme(theme))
            .when(self.entry.add_account, |card| {
                card.child(
                    Note::new("register-add-note")
                        .theme(theme)
                        .child(Text::new("text".into(), m::auth_s_add_note().into())),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_register_username_label())
                            .theme(theme)
                            .control(field),
                    )
                    .child(status),
            )
            .children(unfold("register-chips", show_chips, chips, window, cx))
            .child(
                Button::new("register-address-next")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(m::common_continue())
                    .disabled(!self.handle_ready())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        next.update(cx, |this, cx| this.open_details(window, cx))
                            .ok();
                    }),
            )
            .child(
                row(&theme).child(Spans::new(&m::auth_register_have_account()).interactive(
                    "register-have-account",
                    &theme,
                    move |_, _, cx| {
                        sign_in.update(cx, |this, cx| this.sign_in(cx)).ok();
                    },
                )),
            );
        let wide = thelemail_ui::zoom::unzoom(window.viewport_size().width) >= SIDE_MIN_VIEWPORT;
        if self.paid || !wide {
            return card.into_any_element();
        }
        div()
            .flex()
            .items_start()
            .justify_center()
            .gap(px(SPLIT_GAP))
            .child(card)
            .child(free_side(&domain, &theme))
            .into_any_element()
    }

    pub(super) fn details_card(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let address = self.address(cx);
        let password = Self::password_value(&self.password, cx);
        let confirm = Self::password_value(&self.confirm, cx);
        let requirements = Requirements::of(&password);
        let strength = password::strength(&password);
        let confirmation = password::confirmation(&password, &confirm);
        let (tone, text): (Tone, SharedString) = if let Some(error) = &self.error {
            (Tone::Bad, error.clone())
        } else {
            match confirmation {
                Confirmation::Mismatch => (Tone::Bad, m::auth_register_passwords_mismatch().into()),
                Confirmation::Matches => (Tone::Ok, m::auth_register_passwords_match().into()),
                Confirmation::Empty | Confirmation::Typing => {
                    (Tone::Hint, m::auth_s_confirm_hint().into())
                }
            }
        };
        let change = {
            let this = this.clone();
            Link::new("register-change", m::auth_login_change_email())
                .disabled(self.submitting)
                .theme(theme)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.change_address(window, cx))
                        .ok();
                })
        };
        let address_field = TextField::new("register-address", &self.handle)
            .size(FieldSize::Lg)
            .mono()
            .read_only(true)
            .suffix(format!("@{}", self.domain.as_deref().unwrap_or_default()))
            .label(m::common_email_address())
            .theme(theme);
        let name_field = TextField::new("register-name", &self.name)
            .size(FieldSize::Lg)
            .label(m::auth_register_name_label())
            .disabled(self.submitting)
            .theme(theme);
        let terms = {
            let this = this.clone();
            Checkbox::new("register-terms")
                .checked(self.terms)
                .label_content(
                    m::auth_payment_accept_terms().plain(),
                    Spans::new(&m::auth_payment_accept_terms()).interactive(
                        "register-terms-text",
                        &theme,
                        |tag, _, cx| open_legal(tag, cx),
                    ),
                )
                .disabled(self.submitting)
                .theme(theme)
                .on_change(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.terms = !this.terms;
                        cx.notify();
                    })
                    .ok();
                })
        };
        let ready = self.can_create(cx);
        let submit = this.clone();
        let switch = this.clone();
        let paid = self.paid;
        let password_ready = self.password_ready(cx);
        AuthCard::new("register-details-card", m::auth_register_details_title())
            .lede_content(Spans::new(&m::auth_register_details_for(&address)).text("lede", &theme))
            .theme(theme)
            .child(StepPills::new("register-pills", self.pill_total(), 1).theme(theme))
            .child(
                FieldLabel::new(m::common_email_address())
                    .aux(change)
                    .theme(theme)
                    .control(address_field),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_register_name_label())
                            .theme(theme)
                            .control(name_field),
                    )
                    .child(
                        Fine::new()
                            .theme(theme)
                            .child(Text::new("name-hint".into(), m::auth_s_name_hint().into())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        FieldLabel::new(m::common_password())
                            .theme(theme)
                            .control(self.password.clone()),
                    )
                    .child(
                        PasswordChecks::new(
                            "register-checks",
                            strength.score(),
                            strength_label(strength, requirements),
                        )
                        .check(
                            m::auth_password_req_length(password::MIN_LENGTH),
                            requirements.long_enough,
                        )
                        .check(m::auth_password_req_not_common(), requirements.uncommon)
                        .theme(theme),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        FieldLabel::new(m::auth_register_confirm_label())
                            .theme(theme)
                            .control(self.confirm.clone()),
                    )
                    .child(
                        Status::new("register-confirm-status")
                            .tone(tone)
                            .text(text)
                            .theme(theme),
                    ),
            )
            .when(!paid, |card| card.child(terms))
            .child(
                Button::new("register-create")
                    .primary()
                    .size(Size::Lg)
                    .block()
                    .label(if paid {
                        m::common_continue()
                    } else {
                        m::auth_s_create_account()
                    })
                    .disabled(!ready)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        submit
                            .update(cx, |this, cx| this.continue_details(window, cx))
                            .ok();
                    }),
            )
            .child(row(&theme).child(if paid {
                Link::new("register-free-instead", m::auth_register_free_instead())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        switch
                            .update(cx, |this, cx| this.choose_free(window, cx))
                            .ok();
                    })
            } else {
                Link::new("register-paid-instead", m::auth_register_paid_instead())
                    .disabled(!password_ready)
                    .theme(theme)
                    .on_click(move |_, _, cx| {
                        switch.update(cx, |this, cx| this.choose_paid(cx)).ok();
                    })
            }))
            .child(
                Fine::new().center().theme(theme).child(Text::new(
                    "legal".into(),
                    if paid {
                        m::auth_register_legal_paid().to_owned()
                    } else {
                        m::auth_register_legal_free(domains_line(&self.domains))
                    }
                    .into(),
                )),
            )
            .into_any_element()
    }

    pub(super) fn working_card(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme;
        let address = self.address(cx);
        let lines: Vec<SharedString> = vec![
            m::auth_s_work_keys().into(),
            m::auth_s_work_account().into(),
            m::auth_s_work_open().into(),
        ];
        let len = lines.len();
        let total = self.pill_total();
        let at = if self.ready { len } else { self.stage };
        let fraction = if self.ready {
            1.0
        } else {
            (self.stage + 1) as f32 / (len + 1) as f32
        };
        let title = if self.ready {
            m::auth_register_ready_title()
        } else {
            m::auth_register_working_title()
        };
        let mark = div()
            .flex()
            .justify_center()
            .child(DoneMark::new("register-done-mark").theme(theme));
        let ready_line = Status::new("register-ready")
            .tone(Tone::Ok)
            .text(m::auth_register_ready_line())
            .theme(theme);
        AuthCard::new("register-working-card", title)
            .lede_content(Spans::new(&m::auth_register_working_for(&address)).text("lede", &theme))
            .theme(theme)
            .child(
                StepPills::new("register-pills", total, total - 1)
                    .fraction(fraction)
                    .theme(theme),
            )
            .children(unfold("register-done", self.ready, mark, window, cx))
            .child(WorkSteps::new("register-work", lines, at).theme(theme))
            .map(|card| {
                if self.ready {
                    card.children(unfold("register-ready-line", true, ready_line, window, cx))
                } else {
                    card.child(
                        Fine::new()
                            .theme(theme)
                            .child(Text::new("work-note".into(), m::auth_s_work_note().into())),
                    )
                }
            })
            .into_any_element()
    }

    pub(super) fn submitted_card(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme;
        let this = cx.entity().downgrade();
        let address = self.address(cx);
        let plan = self
            .paid
            .then(|| {
                let tier = self.selection.tier.as_ref()?;
                let catalog = self.catalog.as_ref()?;
                let plan = catalog.plan(tier)?;
                Some(m::auth_register_plan_label(
                    tier_name(tier),
                    per_period(total_cents(plan, &self.selection), self.selection.period),
                ))
            })
            .flatten();
        AuthCard::new(
            "register-submitted-card",
            m::auth_register_submitted_title(),
        )
        .lede_content(
            Spans::new(&m::auth_s_submitted().slot("address", &address)).text("lede", &theme),
        )
        .theme(theme)
        .when_some(plan, |card, plan| {
            card.child(
                Note::new("register-plan-pending")
                    .ok()
                    .theme(theme)
                    .child(Spans::new(&m::auth_register_plan_pending(plan)).text("text", &theme)),
            )
        })
        .child(
            Button::new("register-submitted-sign-in")
                .primary()
                .size(Size::Lg)
                .block()
                .label(m::auth_sign_in())
                .theme(theme)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.sign_in(cx)).ok();
                }),
        )
        .into_any_element()
    }
}

fn free_side(domain: &str, theme: &Theme) -> impl IntoElement {
    let item = |text: AnyElement| {
        div()
            .flex()
            .items_start()
            .gap(px(12.0))
            .text_size(px(SIDE_ITEM * FONT_SANS.size_adjust))
            .line_height(relative(1.45))
            .text_color(theme.color(ColorToken::Fg))
            .child(
                div().flex_none().mt(px(3.0)).child(
                    Icon::hidden(IconName::Check)
                        .size(SIDE_ICON)
                        .color(ColorToken::Primary),
                ),
            )
            .child(div().flex_1().min_w_0().child(text))
    };
    let plain = |key: &'static str, text: &'static str| {
        item(Text::new(key.into(), text.into()).into_any_element())
    };
    let title: SharedString = m::auth_register_side_title().into();
    div()
        .id("register-side")
        .flex()
        .flex_col()
        .flex_none()
        .w(px(SIDE_WIDTH))
        .gap(px(SIDE_GAP))
        .py(px(SIDE_PAD_Y))
        .font_family(FONT_SANS.name)
        .child(
            div()
                .id("title")
                .role(Role::Heading)
                .aria_level(2)
                .aria_label(title.clone())
                .text_size(px(SIDE_TITLE * FONT_SANS.size_adjust))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.25))
                .text_color(theme.color(ColorToken::FgStrong))
                .child(title),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(SIDE_PRICE * FONT_SANS.size_adjust))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.color(ColorToken::FgStrong))
                        .child(Text::new("plan".into(), m::auth_plan_free_name().into())),
                )
                .child(
                    div()
                        .text_size(px(14.0 * FONT_SANS.size_adjust))
                        .text_color(theme.color(ColorToken::FgMuted))
                        .child(Text::new(
                            "price".into(),
                            m::auth_register_side_price().into(),
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(item(
                    Spans::new(&m::auth_register_side_address(domain))
                        .text("address", theme)
                        .into_any_element(),
                ))
                .child(plain("storage", m::auth_register_side_storage()))
                .child(plain("no-card", m::auth_register_side_no_card()))
                .child(plain("upgrade", m::auth_register_side_upgrade())),
        )
        .child(
            div()
                .pt(px(18.0))
                .border_t_1()
                .border_color(theme.color(ColorToken::Border))
                .text_size(px(13.0 * FONT_SANS.size_adjust))
                .line_height(relative(1.5))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new(
                    "keys".into(),
                    m::desktop_register_side_keys().into(),
                )),
        )
}

#[cfg(test)]
mod tests {
    use super::domains_line;

    #[test]
    fn signup_domains_read_as_a_list() {
        assert_eq!(domains_line(&[]), "");
        assert_eq!(domains_line(&["temail.org".into()]), "temail.org");
        assert_eq!(
            domains_line(&["temail.org".into(), "thelemail.com".into()]),
            "temail.org & thelemail.com"
        );
    }
}
