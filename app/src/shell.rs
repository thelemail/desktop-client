use gpui_kit::base::input::Copy;
use gpui_kit::base::{TextSelection, TextSelectionLayer};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyView, AppContext, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, div,
};
use thelemail_core::confirmations::Kind;
use thelemail_i18n::m;
use thelemail_ui::overlay::AccountTransition;
use thelemail_ui::splash::Splash;

use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::ColorToken;

#[cfg(debug_assertions)]
use crate::avatar_gallery::AvatarGallery;
use crate::billing::{self, BillingReturn, Checkout};
#[cfg(debug_assertions)]
use crate::brand_gallery::BrandGallery;
#[cfg(debug_assertions)]
use crate::button_gallery::ButtonGallery;
#[cfg(debug_assertions)]
use crate::choice_gallery::ChoiceGallery;
use crate::chooser::{self, Chooser};
use crate::chrome;
use crate::confirm::{self, Confirm};
#[cfg(debug_assertions)]
use crate::editor_gallery::EditorGallery;
#[cfg(debug_assertions)]
use crate::field_gallery::FieldGallery;
use crate::gate::{Gate, Phase, gate};
#[cfg(debug_assertions)]
use crate::icon_gallery::IconGallery;
use crate::invite::{self, InvitePage};
use crate::leave::{self, Leave};
use crate::login::{self, Login};
use crate::mail::{self, MailShell};
use crate::mirror_scope::ScopePrompt;
#[cfg(debug_assertions)]
use crate::motion_gallery::MotionGallery;
use crate::nav::{Navigator, navigator};
use crate::open_kit::{self, OpenKit};
use crate::open_link::{self, OpenLink};
#[cfg(debug_assertions)]
use crate::overlay_gallery::OverlayGallery;
use crate::reauth::Reauth;
use crate::recover::{self, Recover};
use crate::recovery_page::{self, RecoveryPage};
use crate::register::{self, Register};
use crate::router::{AccountPage, AuthPage, LifecyclePage, Route};
#[cfg(debug_assertions)]
use crate::router::{DebugPage, GalleryTab};
use crate::screens;
#[cfg(debug_assertions)]
use crate::send_gallery::SendGallery;
use crate::settings::{self, Settings};
#[cfg(debug_assertions)]
use crate::states_gallery::StatesGallery;
use crate::switcher::{self, AccountSwitcher};
#[cfg(debug_assertions)]
use crate::trust_gallery::TrustGallery;
use crate::window::FrameSaver;

pub struct Shell {
    nav: Entity<Navigator>,
    gate: Entity<Gate>,
    chooser: Option<Entity<Chooser>>,
    login: Option<Entity<Login>>,
    recover: Option<Entity<Recover>>,
    open_kit: Option<Entity<OpenKit>>,
    recovery: Option<Entity<RecoveryPage>>,
    register: Option<Entity<Register>>,
    invite: Option<Entity<InvitePage>>,
    confirm: Option<Entity<Confirm>>,
    open_link: Option<Entity<OpenLink>>,
    checkout: Option<Entity<Checkout>>,
    billing_return: Option<Entity<BillingReturn>>,
    lifecycle: Option<(u8, LifecyclePage, AnyView)>,
    reauth: Entity<Reauth>,
    leave: Entity<Leave>,
    scope: Entity<ScopePrompt>,
    switcher: Option<Entity<AccountSwitcher>>,
    mail: Option<Entity<MailShell>>,
    settings: Option<Entity<Settings>>,
    mail_timed: bool,
    timed: Option<u64>,
    frame: FrameSaver,
    #[cfg(debug_assertions)]
    motion: Option<Entity<MotionGallery>>,
    #[cfg(debug_assertions)]
    icons: Option<Entity<IconGallery>>,
    #[cfg(debug_assertions)]
    buttons: Option<Entity<ButtonGallery>>,
    #[cfg(debug_assertions)]
    fields: Option<Entity<FieldGallery>>,
    #[cfg(debug_assertions)]
    choices: Option<Entity<ChoiceGallery>>,
    #[cfg(debug_assertions)]
    overlays: Option<Entity<OverlayGallery>>,
    #[cfg(debug_assertions)]
    states: Option<Entity<StatesGallery>>,
    #[cfg(debug_assertions)]
    avatars: Option<Entity<AvatarGallery>>,
    #[cfg(debug_assertions)]
    brand: Option<Entity<BrandGallery>>,
    #[cfg(debug_assertions)]
    editor: Option<Entity<EditorGallery>>,
    #[cfg(debug_assertions)]
    trust: Option<Entity<TrustGallery>>,
    #[cfg(debug_assertions)]
    send: Option<Entity<SendGallery>>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nav = navigator(cx);
        let gate = gate(cx);
        let scope = ScopePrompt::new(cx);
        let reauth = crate::reauth::init(window, cx);
        let leave = cx.global::<crate::leave::LeaveHandle>().0.clone();
        let subscriptions = vec![
            cx.observe(&nav, |_, _, cx| cx.notify()),
            cx.observe_in(&gate, window, |this: &mut Self, gate, window, cx| {
                this.time_switch(&gate, window, cx);
                cx.notify();
            }),
            cx.observe(&scope, |_, _, cx| cx.notify()),
            cx.observe(&reauth, |_, _, cx| cx.notify()),
            cx.observe(&leave, |_, _, cx| cx.notify()),
            cx.observe_window_bounds(window, |this, window, cx| this.frame.changed(window, cx)),
            Theme::follow_system(window, cx),
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    crate::display::refresh(cx);
                }
            }),
        ];
        Self {
            nav,
            gate,
            chooser: None,
            login: None,
            recover: None,
            open_kit: None,
            recovery: None,
            register: None,
            invite: None,
            confirm: None,
            open_link: None,
            checkout: None,
            billing_return: None,
            lifecycle: None,
            reauth: reauth.clone(),
            leave,
            scope,
            switcher: None,
            mail: None,
            settings: None,
            mail_timed: false,
            timed: None,
            frame: FrameSaver::default(),
            #[cfg(debug_assertions)]
            motion: None,
            #[cfg(debug_assertions)]
            icons: None,
            #[cfg(debug_assertions)]
            buttons: None,
            #[cfg(debug_assertions)]
            fields: None,
            #[cfg(debug_assertions)]
            choices: None,
            #[cfg(debug_assertions)]
            overlays: None,
            #[cfg(debug_assertions)]
            states: None,
            #[cfg(debug_assertions)]
            avatars: None,
            #[cfg(debug_assertions)]
            brand: None,
            #[cfg(debug_assertions)]
            editor: None,
            #[cfg(debug_assertions)]
            trust: None,
            #[cfg(debug_assertions)]
            send: None,
            _subscriptions: subscriptions,
        }
    }
}

impl Shell {
    fn time_switch(&mut self, gate: &Entity<Gate>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(switch) = gate
            .read(cx)
            .switch()
            .filter(|s| s.arrived && self.timed != Some(s.serial))
            .cloned()
        else {
            return;
        };
        self.timed = Some(switch.serial);
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                tracing::info!(
                    "switch: {} painted in {:.1} ms",
                    switch.kind,
                    switch.at.elapsed().as_secs_f64() * 1000.0
                );
            });
        });
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let route = self.nav.read(cx).current().clone();
        let root = div()
            .size_full()
            .bg(cx.tokens().color(ColorToken::Bg))
            .text_color(cx.tokens().color(ColorToken::FgMuted))
            .on_action(|_: &Copy, window, cx| {
                let text = TextSelection::selected_text(window, cx);
                let text = text.trim();
                if text.is_empty() {
                    cx.propagate();
                } else {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                }
            })
            .child(TextSelectionLayer)
            .child(leave::render(&self.leave, *cx.tokens(), cx));
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Motion)) {
            let motion = self
                .motion
                .get_or_insert_with(|| cx.new(|cx| MotionGallery::new(window, cx)))
                .clone();
            return root.child(motion);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Icons)) {
            let icons = self
                .icons
                .get_or_insert_with(|| cx.new(|_| IconGallery::new()))
                .clone();
            return root.child(icons);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Buttons)) {
            let buttons = self
                .buttons
                .get_or_insert_with(|| cx.new(|_| ButtonGallery::new()))
                .clone();
            return root.child(buttons);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Fields)) {
            let fields = self
                .fields
                .get_or_insert_with(|| cx.new(|cx| FieldGallery::new(window, cx)))
                .clone();
            return root.child(fields);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Choices)) {
            let choices = self
                .choices
                .get_or_insert_with(|| cx.new(|cx| ChoiceGallery::new(window, cx)))
                .clone();
            return root.child(choices);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Overlays)) {
            let overlays = self
                .overlays
                .get_or_insert_with(|| cx.new(|cx| OverlayGallery::new(window, cx)))
                .clone();
            return root.child(overlays);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::States)) {
            let states = self
                .states
                .get_or_insert_with(|| cx.new(|_| StatesGallery::new()))
                .clone();
            return root.child(states);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Avatars)) {
            let avatars = self
                .avatars
                .get_or_insert_with(|| cx.new(|cx| AvatarGallery::new(window, cx)))
                .clone();
            return root.child(avatars);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Trust)) {
            let trust = self
                .trust
                .get_or_insert_with(|| cx.new(|_| TrustGallery::new()))
                .clone();
            return root.child(trust);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Send)) {
            let send = self
                .send
                .get_or_insert_with(|| cx.new(|_| SendGallery::new()))
                .clone();
            return root.child(send);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Editor)) {
            let editor = self
                .editor
                .get_or_insert_with(|| cx.new(|cx| EditorGallery::new(window, cx)))
                .clone();
            return root.child(editor);
        }
        #[cfg(debug_assertions)]
        if route == Route::Debug(DebugPage::Tokens(GalleryTab::Brand)) {
            let brand = self
                .brand
                .get_or_insert_with(|| cx.new(|cx| BrandGallery::new(window, cx)))
                .clone();
            return root.child(brand);
        }
        let theme = *cx.tokens();
        let (phase, slow, prompt, transition) = {
            let gate = self.gate.read(cx);
            (
                gate.phase(),
                gate.slow(),
                gate.scope_prompt().map(str::to_string),
                gate.transition(),
            )
        };
        if !matches!(&route, Route::Auth(AuthPage::Login(_))) || phase != Phase::Open {
            self.login = None;
        }
        if !matches!(&route, Route::Auth(AuthPage::Recover { .. })) || phase != Phase::Open {
            self.recover = None;
        }
        if !matches!(&route, Route::Auth(AuthPage::OpenKit)) || phase != Phase::Open {
            self.open_kit = None;
        }
        let on_recovery = matches!(
            &route,
            Route::Account {
                page: AccountPage::Recovery { .. },
                ..
            }
        );
        if !on_recovery || phase != Phase::Open {
            self.recovery = None;
        }
        if !matches!(&route, Route::Auth(AuthPage::Register(_))) || phase != Phase::Open {
            self.register = None;
        }
        if !matches!(&route, Route::Auth(AuthPage::Invite(_))) || phase != Phase::Open {
            self.invite = None;
        }
        if !matches!(&route, Route::Auth(AuthPage::OpenLink)) || phase != Phase::Open {
            self.open_link = None;
        }
        let confirming = confirm_page(&route).filter(|_| phase == Phase::Open);
        if confirming.is_none() {
            self.confirm = None;
        }
        if !matches!(
            &route,
            Route::Account {
                page: AccountPage::Checkout(_),
                ..
            }
        ) || phase != Phase::Open
        {
            self.checkout = None;
        }
        if !matches!(
            &route,
            Route::Account {
                page: AccountPage::Lifecycle(LifecyclePage::BillingReturn),
                ..
            }
        ) || phase != Phase::Open
        {
            self.billing_return = None;
        }
        let lifecycle_page = match &route {
            Route::Account {
                slot,
                page: AccountPage::Lifecycle(page),
            } if *page != LifecyclePage::BillingReturn && phase == Phase::Open => {
                Some((*slot, *page))
            }
            _ => None,
        };
        if self
            .lifecycle
            .as_ref()
            .is_some_and(|(slot, page, _)| Some((*slot, *page)) != lifecycle_page)
        {
            self.lifecycle = None;
        }
        let body: AnyElement = if phase != Phase::Open {
            self.chooser = None;
            splash(phase, slow, theme).into_any_element()
        } else if let Route::Auth(AuthPage::Login(entry)) = &route {
            self.chooser = None;
            let login = match &self.login {
                Some(login) if login.read(cx).entry() == entry => login.clone(),
                _ => {
                    let login = login::new(entry.clone(), window, cx);
                    self.login = Some(login.clone());
                    login
                }
            };
            login.into_any_element()
        } else if let Route::Auth(AuthPage::Register(entry)) = &route {
            self.chooser = None;
            let page = match &self.register {
                Some(page) if page.read(cx).entry() == entry => page.clone(),
                _ => {
                    let page = register::new(entry.clone(), window, cx);
                    self.register = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Route::Account {
            slot,
            page: AccountPage::Checkout(order),
        } = &route
        {
            self.chooser = None;
            let page = match &self.checkout {
                Some(page) if page.read(cx).is_for(*slot, order) => page.clone(),
                _ => {
                    let page = billing::checkout(*slot, order.clone(), window, cx);
                    self.checkout = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Route::Account {
            slot,
            page: AccountPage::Lifecycle(LifecyclePage::BillingReturn),
        } = &route
        {
            self.chooser = None;
            let page = match &self.billing_return {
                Some(page) if page.read(cx).slot() == *slot => page.clone(),
                _ => {
                    let page = billing::billing_return(*slot, window, cx);
                    self.billing_return = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Some((slot, page)) = lifecycle_page
            && let Some(view) = match &self.lifecycle {
                Some((_, _, view)) => Some(view.clone()),
                None => crate::lifecycle::view(slot, page, window, cx).inspect(|view| {
                    self.lifecycle = Some((slot, page, view.clone()));
                }),
            }
        {
            self.chooser = None;
            view.into_any_element()
        } else if let Route::Auth(AuthPage::Invite(token)) = &route {
            self.chooser = None;
            let page = match &self.invite {
                Some(page) if page.read(cx).is_for(token) => page.clone(),
                _ => {
                    let page = invite::new(token.clone(), window, cx);
                    self.invite = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Route::Auth(AuthPage::OpenLink) = &route {
            self.chooser = None;
            let page = self
                .open_link
                .get_or_insert_with(|| open_link::new(window, cx))
                .clone();
            page.into_any_element()
        } else if let Route::Auth(AuthPage::OpenKit) = &route {
            self.chooser = None;
            let page = self
                .open_kit
                .get_or_insert_with(|| open_kit::new(window, cx))
                .clone();
            page.into_any_element()
        } else if let Some((kind, token)) = confirming {
            self.chooser = None;
            let page = match &self.confirm {
                Some(page) if page.read(cx).is_for(kind, &token) => page.clone(),
                _ => {
                    let page = confirm::new(kind, token, cx);
                    self.confirm = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Route::Auth(AuthPage::Recover { email }) = &route {
            self.chooser = None;
            let recover = match &self.recover {
                Some(recover) if recover.read(cx).is_for(email, cx) => recover.clone(),
                _ => {
                    let recover = recover::new(email.clone(), window, cx);
                    self.recover = Some(recover.clone());
                    recover
                }
            };
            recover.into_any_element()
        } else if let Route::Account {
            slot,
            page: AccountPage::Recovery { redirect },
        } = &route
        {
            self.chooser = None;
            let page = match &self.recovery {
                Some(page) if page.read(cx).is_for(*slot, redirect) => page.clone(),
                _ => {
                    let page = recovery_page::new(*slot, redirect.clone(), window, cx);
                    self.recovery = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else if let Route::Auth(AuthPage::Chooser { redirect }) = &route {
            let chooser = match &self.chooser {
                Some(chooser) => {
                    let redirect = redirect.clone();
                    chooser.update(cx, |c, _| c.set_redirect(redirect));
                    chooser.clone()
                }
                None => {
                    let chooser = chooser::new(redirect.clone(), cx);
                    self.chooser = Some(chooser.clone());
                    chooser
                }
            };
            chooser.into_any_element()
        } else if let (true, Some(slot), Some(account_id)) = (
            screens::is_mail(&route),
            route.slot(),
            self.gate.read(cx).active().map(str::to_string),
        ) {
            self.chooser = None;
            let switcher = self
                .switcher
                .get_or_insert_with(|| switcher::new(cx))
                .clone();
            let shell = match &self.mail {
                Some(shell) if shell.read(cx).is_for(&account_id, slot) => shell.clone(),
                _ => {
                    let cold = (!self.mail_timed).then(|| self.gate.read(cx).started_at());
                    self.mail_timed = true;
                    let shell = mail::new(account_id, slot, switcher, cold, window, cx);
                    self.mail = Some(shell.clone());
                    shell
                }
            };
            shell.into_any_element()
        } else if let (
            Route::Account {
                slot,
                page: AccountPage::Settings(section),
            },
            Some(account_id),
        ) = (&route, self.gate.read(cx).active().map(str::to_string))
        {
            self.chooser = None;
            let page = match &self.settings {
                Some(page) if page.read(cx).is_for(&account_id, *slot) => {
                    let section = section.clone();
                    page.update(cx, |page, cx| page.show(section, cx));
                    page.clone()
                }
                _ => {
                    let page = settings::new(account_id, *slot, section.clone(), window, cx);
                    self.settings = Some(page.clone());
                    page
                }
            };
            page.into_any_element()
        } else {
            self.chooser = None;
            screens::render(&route, cx)
        };
        let on_settings = matches!(
            &route,
            Route::Account {
                page: AccountPage::Settings(_),
                ..
            }
        );
        if !on_settings || phase != Phase::Open {
            self.settings = None;
        }
        if !screens::is_mail(&route) || phase != Phase::Open {
            self.mail = None;
        }
        let prompt = prompt.map(|account_id| {
            self.scope
                .read(cx)
                .render(&self.scope, &self.gate, &account_id, theme)
        });
        let own_chrome = phase == Phase::Open
            && ((on_settings && self.settings.is_some())
                || (screens::is_mail(&route) && self.mail.is_some()));
        let framed = div()
            .size_full()
            .flex()
            .flex_col()
            .when(!own_chrome, |el| el.child(chrome::strip(window, cx, theme)))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body));
        root.child(framed)
            .children(prompt)
            .child(self.reauth.clone())
            .child(crate::account_head::dialog(&self.gate, theme, cx))
            .child(AccountTransition::new("account-transition", transition).theme(theme))
    }
}

fn confirm_page(route: &Route) -> Option<(Kind, Option<String>)> {
    match route {
        Route::Auth(AuthPage::ForwardingConfirm { token }) => {
            Some((Kind::Forwarding, token.clone()))
        }
        Route::Auth(AuthPage::NotificationEmailConfirm { token }) => {
            Some((Kind::NotificationEmail, token.clone()))
        }
        _ => None,
    }
}

fn splash(phase: Phase, slow: bool, theme: Theme) -> impl IntoElement {
    let status = match phase {
        Phase::Checking => m::desktop_startup_checking(),
        Phase::Starting | Phase::Open => m::desktop_startup_opening(),
    };
    Splash::new("splash", status)
        .note(slow.then(m::desktop_startup_slow))
        .theme(theme)
}
