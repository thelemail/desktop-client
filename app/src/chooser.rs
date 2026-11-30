use std::collections::HashSet;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, div, px,
};
use thelemail_core::accounts::AccountRecord;
use thelemail_core::{CoreEvent, session};
use thelemail_i18n::m;
use thelemail_ui::auth::AuthCard;
use thelemail_ui::avatar::sender;
use thelemail_ui::button::{Button, Size, Variant};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::overlay::ConfirmDialog;
use thelemail_ui::rich::Spans;
use thelemail_ui::state::INDICATOR_MIN;
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_MONO, FONT_SANS};

use crate::bridge::{Hub, HubEvent};
use crate::nav::navigator;
use crate::router::{AuthPage, Entry, Route, resolve_return_to};
use crate::services::Services;

#[derive(Debug, Clone)]
struct Row {
    record: AccountRecord,
    name: Option<String>,
    avatar_path: Option<String>,
}

pub struct Chooser {
    redirect: Option<String>,
    unlocked: HashSet<String>,
    opening: Option<String>,
    removing: Option<Row>,
    busy: bool,
    error: Option<SharedString>,
    _events: gpui_kit::Subscription,
}

impl Chooser {
    pub fn new(redirect: Option<String>, cx: &mut Context<Self>) -> Self {
        let hub = cx.global::<Hub>().0.clone();
        let events = cx.subscribe(&hub, |this, _, event, cx| {
            if let HubEvent::Core(
                CoreEvent::Keystore(_)
                | CoreEvent::ProfileChanged { .. }
                | CoreEvent::AvatarsChanged { .. },
            ) = event
            {
                this.refresh(cx);
            }
        });
        let mut chooser = Self {
            redirect,
            unlocked: HashSet::new(),
            opening: None,
            removing: None,
            busy: false,
            error: None,
            _events: events,
        };
        chooser.refresh(cx);
        chooser
    }

    pub fn set_redirect(&mut self, redirect: Option<String>) {
        self.redirect = redirect;
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        cx.spawn(async move |this, cx| {
            let status = runtime
                .spawn_blocking(move || thelemail_core::keystore::status(&core))
                .await;
            let Ok(status) = status else {
                return;
            };
            let unlocked = status
                .accounts
                .into_iter()
                .filter(|a| a.unlocked)
                .map(|a| a.account_id)
                .collect();
            let _ = this.update(cx, |this, cx| {
                this.unlocked = unlocked;
                cx.notify();
            });
        })
        .detach();
    }

    fn rows(cx: &App) -> Vec<Row> {
        let core = cx.global::<Services>().core();
        core.accounts()
            .recent()
            .into_iter()
            .map(|record| {
                let profile = core.account().profile(&record.account_id);
                let me = profile.data();
                let name = me
                    .map(|me| me.full_name.trim().to_string())
                    .filter(|name| !name.is_empty() && *name != record.email);
                Row {
                    avatar_path: me.and_then(|me| me.avatar_path.clone()),
                    name,
                    record,
                }
            })
            .collect()
    }

    fn open(&mut self, row: &Row, cx: &mut Context<Self>) {
        if self.opening.is_some() {
            return;
        }
        self.opening = Some(row.record.account_id.clone());
        cx.notify();
        let route = resolve_return_to(self.redirect.as_deref(), row.record.slot);
        navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
    }

    fn add(&mut self, register: bool, cx: &mut Context<Self>) {
        let entry = Entry::add_account(self.redirect.clone());
        let route = if register {
            Route::Auth(AuthPage::Register(entry))
        } else {
            Route::login(entry)
        };
        navigator(cx).update(cx, |nav, cx| nav.push(route, cx));
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.removing.clone() else {
            return;
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = cx.global::<Services>().core().clone();
        let runtime = cx.global::<Services>().runtime().clone();
        let id = row.record.account_id.clone();
        cx.spawn(async move |this, cx| {
            let done = runtime
                .spawn(async move { session::sign_out(&core, &id).await })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match done {
                    Ok(()) => {
                        this.removing = None;
                        this.after_remove(cx);
                    }
                    Err(err) => {
                        tracing::warn!("chooser: removing an account failed: {err}");
                        this.error = Some(m::mail_remove_account_failed().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn after_remove(&mut self, cx: &mut Context<Self>) {
        let accounts = cx.global::<Services>().core().accounts().list();
        let next = match accounts.as_slice() {
            [] => Some(Route::login(Entry::default())),
            [only] => Some(resolve_return_to(self.redirect.as_deref(), only.slot)),
            _ => None,
        };
        if let Some(next) = next {
            navigator(cx).update(cx, |nav, cx| nav.reset(next, cx));
        }
    }
}

fn act(
    this: &WeakEntity<Chooser>,
    f: impl Fn(&mut Chooser, &mut Context<Chooser>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let this = this.clone();
    move |_, cx| {
        this.update(cx, |this, cx| f(this, cx)).ok();
    }
}

fn click(
    this: &WeakEntity<Chooser>,
    f: impl Fn(&mut Chooser, &mut Context<Chooser>) + 'static,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    let act = act(this, f);
    move |_, window, cx| act(window, cx)
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let this = cx.entity().downgrade();
        let rows = Self::rows(cx);
        let showing_opening = thelemail_ui::load_state::indicator(
            "chooser-opening".into(),
            self.opening.is_some(),
            self.opening.clone(),
            INDICATOR_MIN,
            window,
            cx,
        );
        let mut list = div().flex().flex_col().gap(px(8.0));
        for (index, row) in rows.iter().enumerate() {
            let unlocked = self.unlocked.contains(&row.record.account_id);
            let opening =
                showing_opening && self.opening.as_deref() == Some(row.record.account_id.as_str());
            list = list.child(self.row(index, row, (unlocked, opening), &theme, &this, cx));
        }
        let more = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .pt(px(14.0))
            .border_t_1()
            .border_color(theme.color(ColorToken::Border))
            .child(link(
                "chooser-sign-in",
                IconName::ArrowRightToBracket,
                m::auth_picker_sign_in_another(),
                &theme,
                click(&this, |this, cx| this.add(false, cx)),
            ))
            .child(link(
                "chooser-create",
                IconName::UserPlus,
                m::auth_picker_create_new(),
                &theme,
                click(&this, |this, cx| this.add(true, cx)),
            ));
        let card = AuthCard::new("chooser-card", m::auth_picker_title())
            .eyebrow(m::auth_picker_eyebrow())
            .theme(theme)
            .child(list)
            .child(more)
            .child(
                div()
                    .text_size(px(12.0 * FONT_SANS.size_adjust))
                    .line_height(px(12.0 * 1.6))
                    .text_color(theme.color(ColorToken::FgFaint))
                    .child(m::auth_picker_note()),
            );
        let removing = self.removing.clone();
        let dialog = removing.map(|row| {
            let subtitle = match &row.name {
                Some(name) => format!("{name} · {}", row.record.email),
                None => row.record.email.clone(),
            };
            ConfirmDialog::new(
                "chooser-remove",
                m::mail_remove_account_title(),
                m::mail_remove_account_confirm(),
            )
            .open(true)
            .danger()
            .icon(IconName::UserXmark)
            .subtitle(subtitle)
            .busy(self.busy)
            .error(self.error.clone())
            .theme(theme)
            .child(div().text_color(theme.color(ColorToken::FgMuted)).child(
                Spans::new(&m::mail_remove_account_body_mirrored(&row.record.email)).styled(&theme),
            ))
            .on_confirm(act(&this, |this, cx| this.remove(cx)))
            .on_close(act(&this, |this, cx| {
                if !this.busy {
                    this.removing = None;
                    this.error = None;
                    cx.notify();
                }
            }))
        });
        let page = AuthPage::Chooser {
            redirect: self.redirect.clone(),
        };
        crate::auth_shell::shell(&page, theme, cx)
            .child(card)
            .when_some(dialog, |shell, dialog| shell.overlay(dialog))
    }
}

impl Chooser {
    fn row(
        &self,
        index: usize,
        row: &Row,
        (unlocked, opening): (bool, bool),
        theme: &Theme,
        this: &WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let who = sender(
            row.name.as_deref().unwrap_or_default(),
            &row.record.email,
            None,
        );
        let (bg, fg) = if unlocked {
            (ColorToken::Primary, ColorToken::PrimaryFg)
        } else {
            (ColorToken::Pine100, ColorToken::Pine700)
        };
        let avatar = crate::avatars::own_avatar(
            cx,
            ("chooser-avatar", index),
            &row.record.account_id,
            row.avatar_path.as_deref(),
            &who,
        )
        .size(38.0)
        .tones(bg, fg)
        .theme(*theme);
        let state: SharedString = if opening {
            format!("{}…", m::account_transition_opening_plain()).into()
        } else if unlocked {
            m::auth_picker_state_signed_in().into()
        } else {
            m::auth_picker_state_locked().into()
        };
        let disabled = self.opening.is_some();
        let target = row.clone();
        let removing = row.clone();
        let group: SharedString = format!("chooser-item-{index}").into();
        div()
            .relative()
            .group(group.clone())
            .child(
                div()
                    .id(("chooser-row", index))
                    .flex()
                    .items_center()
                    .gap(px(13.0))
                    .w_full()
                    .py(px(12.0))
                    .pl(px(12.0))
                    .pr(px(48.0))
                    .border_1()
                    .border_color(theme.color(ColorToken::Border))
                    .rounded(px(12.0))
                    .when(disabled, |el| el.opacity(0.6))
                    .when(!disabled, |el| {
                        el.cursor_pointer()
                            .hover(|s| {
                                s.bg(theme.color(ColorToken::BgRaised))
                                    .border_color(theme.color(ColorToken::BorderStrong))
                            })
                            .on_click(click(this, move |this, cx| this.open(&target, cx)))
                    })
                    .child(avatar)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .flex_1()
                            .min_w_0()
                            .when_some(row.name.clone(), |el, name| {
                                el.child(
                                    div()
                                        .truncate()
                                        .text_size(px(13.5 * FONT_SANS.size_adjust))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.color(ColorToken::FgStrong))
                                        .child(name),
                                )
                            })
                            .child(
                                div()
                                    .truncate()
                                    .font_family(FONT_MONO.name)
                                    .text_size(px(if row.name.is_some() { 12.5 } else { 13.0 }
                                        * FONT_MONO.size_adjust))
                                    .text_color(theme.color(if row.name.is_some() {
                                        ColorToken::FgMuted
                                    } else {
                                        ColorToken::FgStrong
                                    }))
                                    .child(row.record.email.clone()),
                            )
                            .child(
                                div()
                                    .mt(px(2.0))
                                    .text_size(px(10.5 * FONT_SANS.size_adjust))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.color(if unlocked {
                                        ColorToken::Pine700
                                    } else {
                                        ColorToken::FgMuted
                                    }))
                                    .child(state.to_uppercase()),
                            ),
                    )
                    .when(unlocked, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .group_hover(group.clone(), |s| s.invisible())
                                .child(
                                    Icon::hidden(IconName::ChevronRight)
                                        .size(16.0)
                                        .color(ColorToken::FgFaint),
                                ),
                        )
                    }),
            )
            .when(!disabled, |el| {
                el.child(
                    div()
                        .absolute()
                        .right(px(8.0))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .when(unlocked, |el| {
                            el.invisible().group_hover(group, |s| s.visible())
                        })
                        .child(
                            Button::new(("chooser-remove", index))
                                .variant(Variant::GhostDanger)
                                .size(Size::IconSm)
                                .icon(IconName::Xmark)
                                .tooltip(m::auth_picker_remove_title())
                                .accessibility_label(m::auth_picker_remove_label(&row.record.email))
                                .theme(*theme)
                                .on_click({
                                    let ask = click(this, move |this, cx| {
                                        this.removing = Some(removing.clone());
                                        this.error = None;
                                        cx.notify();
                                    });
                                    move |event, window, cx| {
                                        cx.stop_propagation();
                                        ask(event, window, cx);
                                    }
                                }),
                        ),
                )
            })
    }
}

fn link(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    theme: &Theme,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.0))
        .py(px(10.0))
        .px(px(8.0))
        .rounded(px(10.0))
        .cursor_pointer()
        .text_size(px(14.0 * FONT_SANS.size_adjust))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.color(ColorToken::Link))
        .hover(|s| s.bg(theme.color(ColorToken::BgRaised)))
        .on_click(on_click)
        .child(Icon::hidden(icon).size(17.0).color(ColorToken::Link))
        .child(label)
}

pub fn new(redirect: Option<String>, cx: &mut App) -> gpui_kit::Entity<Chooser> {
    cx.new(|cx| Chooser::new(redirect, cx))
}
