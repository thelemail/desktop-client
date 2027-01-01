use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, FontWeight, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Text, Window, div,
};
use thelemail_i18n::m;
use thelemail_ui::feedback::{Status, Tone};
use thelemail_ui::icon_tile::IconTile;
use thelemail_ui::icons::IconName;
use thelemail_ui::overlay::{Dialog, DialogSize, Toast, Toasts};
use thelemail_ui::settings::CeremonySteps;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_SANS};
use thelemail_ui::zoom::px;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Password,
    TwoFactor,
    Passkey,
    BackupCodes,
    Recovery,
    Keys,
    ImportKey,
    Alias,
    Delegation,
    Forwarding,
    Member { business: bool },
    FamilyInvite,
    FamilyStart,
    Delete,
}

impl Kind {
    pub fn done(self) -> Option<&'static str> {
        match self {
            Self::Password => Some(m::store_ceremony_done_password()),
            Self::TwoFactor => Some(m::store_ceremony_done_twofa()),
            Self::Passkey => Some(m::settings_passkey_done_title()),
            Self::BackupCodes => None,
            Self::Recovery => Some(m::offline_kit_done_title()),
            Self::Keys => Some(m::store_ceremony_done_keys()),
            Self::ImportKey => None,
            Self::Alias => Some(m::store_ceremony_done_alias()),
            Self::Delegation | Self::Forwarding | Self::Delete => None,
            Self::Member { business: true } => Some(m::store_ceremony_done_member_business()),
            Self::Member { business: false } | Self::FamilyInvite => {
                Some(m::store_ceremony_done_family_invite())
            }
            Self::FamilyStart => Some(m::store_ceremony_done_family()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CeremonyEvent {
    Closed,
    Completed,
}

pub trait Ceremony: Render + EventEmitter<CeremonyEvent> {}

impl<T: Render + EventEmitter<CeremonyEvent>> Ceremony for T {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostEvent {
    Completed(Kind),
}

struct Open {
    kind: Kind,
    view: AnyView,
    _subscription: Subscription,
}

#[derive(Default)]
pub struct CeremonyHost {
    open: Option<Open>,
}

impl EventEmitter<HostEvent> for CeremonyHost {}

pub fn new(cx: &mut App) -> Entity<CeremonyHost> {
    cx.new(|_| CeremonyHost::default())
}

impl CeremonyHost {
    pub fn kind(&self) -> Option<Kind> {
        self.open.as_ref().map(|o| o.kind)
    }

    pub fn launch<V: Ceremony>(&mut self, kind: Kind, view: Entity<V>, cx: &mut Context<Self>) {
        let subscription = cx.subscribe(
            &view,
            |this: &mut Self, _, event: &CeremonyEvent, cx: &mut Context<Self>| {
                let Some(kind) = this.kind() else {
                    return;
                };
                this.open = None;
                if *event == CeremonyEvent::Completed {
                    cx.emit(HostEvent::Completed(kind));
                }
                cx.notify();
            },
        );
        self.open = Some(Open {
            kind,
            view: view.into(),
            _subscription: subscription,
        });
        cx.notify();
    }
}

pub fn announce_done(kind: Kind, window: &mut Window, cx: &mut App) {
    let text = kind.done().unwrap_or(m::common_done());
    Toasts::push(window, cx, Toast::success(text));
}

impl Render for CeremonyHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        match &self.open {
            Some(open) => open.view.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }
}

pub fn shell(
    id: &'static str,
    icon: IconName,
    eyebrow: &'static str,
    title: impl Into<SharedString>,
    steps: Option<(Vec<&'static str>, usize)>,
    theme: Theme,
) -> Dialog {
    let mut dialog = Dialog::new(id)
        .open(true)
        .size(DialogSize::Wide)
        .icon(icon)
        .eyebrow(eyebrow)
        .title(title)
        .theme(theme);
    if let Some((labels, current)) = steps {
        dialog = dialog.child(
            div().pb(px(6.0)).child(
                CeremonySteps::new(SharedString::from(format!("{id}-steps")), labels, current)
                    .theme(theme),
            ),
        );
    }
    dialog
}

pub fn pane() -> gpui_kit::Div {
    div().flex().flex_col().gap(px(14.0))
}

pub fn done_screen(
    icon: IconName,
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    theme: Theme,
) -> gpui_kit::Div {
    let tint = (ColorToken::Success100, ColorToken::Success700);
    outcome_screen(icon, tint, title, desc, theme)
}

pub fn warning_screen(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    theme: Theme,
) -> gpui_kit::Div {
    let tint = (ColorToken::Warning100, ColorToken::Warning700);
    outcome_screen(IconName::Warning, tint, title, desc, theme)
}

fn outcome_screen(
    icon: IconName,
    (fill, ink): (ColorToken, ColorToken),
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    theme: Theme,
) -> gpui_kit::Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.0))
        .py(px(18.0))
        .text_center()
        .child(IconTile::new(
            icon,
            56.0,
            24.0,
            theme.color(fill),
            theme.color(ink),
        ))
        .child(
            div()
                .font_family(FONT_SANS.name)
                .text_size(px(17.0 * FONT_SANS.size_adjust))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.color(ColorToken::FgStrong))
                .child(Text::new("done-title".into(), title.into())),
        )
        .child(
            div()
                .max_w(px(400.0))
                .font_family(FONT_SANS.name)
                .text_size(px(13.0 * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
                .child(Text::new("done-desc".into(), desc.into())),
        )
}

pub fn error_line(id: &'static str, text: impl Into<SharedString>, theme: Theme) -> Status {
    Status::new(id).tone(Tone::Bad).text(text).theme(theme)
}
