mod catalogue;
mod find;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::input::{Enter, Escape, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter,
    Focusable as _, FontWeight, HighlightStyle, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, StyledText, Subscription, Window, actions, div, relative,
};
use thelemail_core::account::draft::Draft;
use thelemail_core::account::settings::ReplyDefault;
use thelemail_i18n::{TimeFormat, m};
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::artwork::Artwork;
use thelemail_ui::empty_state::EmptyState;
use thelemail_ui::face::{Face, FaceExt as _};
use thelemail_ui::field::{FieldSize, SearchField};
use thelemail_ui::icons::{Icon, IconName};
use thelemail_ui::kbd::Kbd;
use thelemail_ui::motion::{MENU, Moving as _};
use thelemail_ui::overlay::{Align, Layer, Place, Placement, anchored_passive, bounds_of};
use thelemail_ui::theme::{ActiveTokens, Theme};
use thelemail_ui::tokens::{ColorToken, FONT_SANS, ShadowToken};
use thelemail_ui::zoom::px;

pub use self::catalogue::Setting;
use self::find::{Fields, hits};
use crate::services::Services;

actions!(settings, [FindSetting]);

const SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌘ K"
} else {
    "Ctrl K"
};
const MENU_OFFSET: f32 = 10.0;
const MENU_MAX_HEIGHT: f32 = 560.0;
const MENU_MAX_SHARE: f32 = 0.7;
const ITEM_MIN_H: f32 = 56.0;
const ITEM_ICON: f32 = 18.0;
const TITLE_FONT: f32 = 15.0;
const TITLE_WEIGHT: f32 = 580.0;
const HIT_WEIGHT: f32 = 695.0;
const VALUE_MAX: f32 = 220.0;

pub enum SearchEvent {
    Picked(Setting),
    Left,
}

pub struct SearchBox {
    draft: Arc<Draft>,
    input: Entity<InputState>,
    field: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
    settings: Vec<Setting>,
    query: String,
    dismissed: bool,
    highlight: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for SearchBox {}

pub fn new(draft: Arc<Draft>, window: &mut Window, cx: &mut App) -> Entity<SearchBox> {
    cx.new(|cx| {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(m::settings_find_placeholder()));
        let subscriptions = vec![cx.subscribe_in(&input, window, SearchBox::on_input)];
        SearchBox {
            draft,
            input,
            field: Rc::default(),
            scroll: ScrollHandle::new(),
            settings: catalogue::settings(),
            query: String::new(),
            dismissed: false,
            highlight: 0,
            _subscriptions: subscriptions,
        }
    })
}

fn switch(on: bool) -> &'static str {
    if on {
        m::settings_security_on()
    } else {
        m::settings_off()
    }
}

impl SearchBox {
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismissed = false;
        self.input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    pub fn relabel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings = catalogue::settings();
        self.input.update(cx, |state, cx| {
            state.set_placeholder(m::settings_find_placeholder(), window, cx);
        });
        cx.notify();
    }

    fn on_input(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.query = self.input.read(cx).value().to_string();
                self.dismissed = false;
                self.move_to(0);
            }
            InputEvent::Focus => {
                self.dismissed = false;
                self.move_to(0);
            }
            InputEvent::Blur | InputEvent::PressEnter { .. } => {}
        }
        cx.notify();
    }

    fn move_to(&mut self, index: usize) {
        self.highlight = index;
        self.scroll.scroll_to_item(index);
    }

    fn results(&self) -> Vec<&Setting> {
        if self.query.trim().is_empty() {
            return catalogue::quick(&self.settings);
        }
        find::find(&self.query, &self.settings, |s| Fields {
            title: s.title,
            words: s.words,
            section: s.place(),
        })
    }

    fn value(&self, setting: &Setting, cx: &App) -> Option<&'static str> {
        let target = setting.target?;
        let device = || cx.global::<Services>().core().settings().current();
        let values = self.draft.values();
        Some(match target {
            catalogue::THEME => crate::appearance::label(cx.tokens().choice),
            catalogue::MARK_READ => {
                super::mail::reading::mark_read_label(values.open_message.mark_read)
            }
            catalogue::REPLY_BUTTON => match values.composing.reply_default {
                ReplyDefault::All => m::settings_sending_reply_all(),
                ReplyDefault::Reply => m::settings_sending_reply(),
            },
            catalogue::CONFIRM_EXTERNAL => switch(values.composing.confirm_external),
            catalogue::WARN_SUBJECT => switch(values.composing.confirm_subject),
            catalogue::WARN_UNENCRYPTED => switch(values.composing.confirm_unencrypted),
            catalogue::STRIP_TRACKING => switch(values.privacy.strip_tracking_params),
            catalogue::SPAM_HEADERS => switch(values.share_spam_headers()),
            catalogue::TIME_FORMAT => match values.localization.time_format {
                TimeFormat::H24 => m::settings_region_time_24h(),
                TimeFormat::H12 => m::settings_region_time_12h(),
            },
            catalogue::MEANING => switch(device().meaning_search),
            catalogue::SCANS => switch(device().scan_text),
            catalogue::HISTORY => switch(device().recent_searches),
            _ => return None,
        })
    }

    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn open(&self, window: &Window, cx: &App) -> bool {
        self.focused(window, cx) && !self.dismissed
    }

    fn on_step(&mut self, down: bool, window: &Window, cx: &mut Context<Self>) {
        let count = self.results().len();
        if !self.focused(window, cx) || count == 0 {
            return;
        }
        cx.stop_propagation();
        if self.dismissed {
            self.dismissed = false;
        } else if down {
            self.move_to((self.highlight + 1) % count);
        } else {
            self.move_to((self.highlight + count - 1) % count);
        }
        cx.notify();
    }

    fn on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.prevent_default();
        if !self.open(window, cx) {
            return;
        }
        if let Some(setting) = self.results().get(self.highlight).copied().cloned() {
            self.pick(setting, window, cx);
        }
    }

    fn on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.query.is_empty() {
            cx.emit(SearchEvent::Left);
        } else {
            self.clear(window, cx);
        }
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.clear();
        self.move_to(0);
        self.input
            .update(cx, |state, cx| state.set_value("", window, cx));
    }

    fn pick(&mut self, setting: Setting, window: &mut Window, cx: &mut Context<Self>) {
        self.clear(window, cx);
        self.dismissed = true;
        cx.emit(SearchEvent::Picked(setting));
        cx.notify();
    }

    fn item(
        &self,
        index: usize,
        setting: &Setting,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = index == self.highlight;
        let ink = if active {
            ColorToken::Pine700
        } else {
            ColorToken::FgStrong
        };
        let hit = HighlightStyle {
            color: Some(theme.color(ColorToken::Pine700)),
            font_weight: Some(FontWeight(HIT_WEIGHT)),
            ..Default::default()
        };
        let title = StyledText::new(setting.title).with_highlights(
            hits(setting.title, &self.query)
                .into_iter()
                .map(|r| (r, hit)),
        );
        let muted = |size: f32| {
            div()
                .text_size(px(size * FONT_SANS.size_adjust))
                .line_height(relative(1.35))
                .text_color(theme.color(ColorToken::FgMuted))
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
        };
        let picked = setting.clone();
        div()
            .id(("settings-find-option", index))
            .role(Role::ListBoxOption)
            .aria_label(format!("{}, {}", setting.title, setting.place()))
            .aria_selected(active)
            .when(active, |el| el.aria_active_descendant())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(13.0))
            .min_h(px(ITEM_MIN_H))
            .px(px(12.0))
            .py(px(9.0))
            .when(active, |el| {
                el.face(Face::new(theme.color(ColorToken::Pine100)))
            })
            .cursor_pointer()
            .on_hover(cx.listener(move |this, over, _, cx| {
                if *over && this.highlight != index {
                    this.highlight = index;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.pick(picked.clone(), window, cx);
                }),
            )
            .child(
                Icon::hidden(setting.icon)
                    .size(ITEM_ICON)
                    .color(ColorToken::Primary),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(TITLE_FONT * FONT_SANS.size_adjust))
                            .font_weight(FontWeight(TITLE_WEIGHT))
                            .line_height(relative(1.35))
                            .text_color(theme.color(ink))
                            .child(title),
                    )
                    .child(muted(13.0).child(setting.place())),
            )
            .children(
                self.value(setting, cx)
                    .map(|value| muted(13.5).flex_none().max_w(px(VALUE_MAX)).child(value)),
            )
            .child(
                Icon::hidden(IconName::Next)
                    .size(14.0)
                    .color(ColorToken::FgMuted),
            )
            .into_any_element()
    }

    fn menu(&self, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = ElementId::from("settings-find-menu");
        let look = MENU.sample(id.clone(), true, window, cx);
        let trigger = self.field.get();
        let asked = !self.query.trim().is_empty();
        let results: Vec<Setting> = self.results().into_iter().cloned().collect();
        let none = results.is_empty();
        let heading: SharedString = if asked {
            m::settings_find_results(results.len() as u64).into()
        } else {
            m::settings_find_jump().into()
        };
        let rows: Vec<_> = results
            .iter()
            .enumerate()
            .map(|(i, setting)| self.item(i, setting, theme, cx))
            .collect();
        let small = |size: f32| {
            div()
                .text_size(px(size * FONT_SANS.size_adjust))
                .text_color(theme.color(ColorToken::FgMuted))
        };
        let help = |keys: &'static str, text: &'static str| {
            small(12.5)
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(Kbd::new(keys).theme(theme))
                .child(text)
        };
        let max = (thelemail_ui::zoom::unzoom(window.viewport_size().height) * MENU_MAX_SHARE)
            .min(MENU_MAX_HEIGHT);
        let panel = div()
            .id("settings-find-panel")
            .w(trigger.size.width)
            .max_h(px(max))
            .flex()
            .flex_col()
            .font_family(FONT_SANS.name)
            .face(Face::new(theme.color(ColorToken::Surface)).edge(theme.color(ColorToken::Border)))
            .shadow(theme.shadow(ShadowToken::Md))
            .look(&look)
            .when(!none, |el| {
                el.child(
                    small(13.0)
                        .id("settings-find-heading")
                        .flex_none()
                        .px(px(20.0))
                        .pt(px(13.0))
                        .pb(px(6.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(heading)
                        .a11y_state(false, false)
                        .live(gpui_kit::accesskit::Live::Polite),
                )
                .child(
                    div()
                        .id("settings-find-rows")
                        .role(Role::ListBox)
                        .aria_label(m::settings_find_placeholder())
                        .track_scroll(&self.scroll)
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(8.0))
                        .pb(px(8.0))
                        .children(rows),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(18.0))
                        .px(px(20.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(theme.color(ColorToken::BorderSoft))
                        .child(help("↑ ↓", m::settings_find_navigate()))
                        .child(help("↵", m::common_open()))
                        .child(help("Esc", m::common_close())),
                )
            })
            .when(none, |el| {
                el.child(
                    EmptyState::new("settings-find-none", m::settings_find_none())
                        .artwork(Artwork::ReadingGlasses)
                        .description(m::settings_find_none_hint())
                        .compact()
                        .theme(theme),
                )
            });
        anchored_passive(
            &id,
            Layer::Popover,
            0,
            Place::Side {
                trigger,
                placement: Placement::Bottom,
                align: Align::Start,
                offset: px(MENU_OFFSET),
            },
            panel,
            window,
            cx,
        )
    }
}

impl Render for SearchBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.tokens();
        let menu = self.open(window, cx).then(|| self.menu(theme, window, cx));
        let this = cx.weak_entity();
        let field = SearchField::new("settings-find", &self.input)
            .size(FieldSize::Lg)
            .shortcut(SHORTCUT)
            .label(m::settings_find_placeholder())
            .theme(theme)
            .when(!self.query.is_empty(), |field| {
                field.clear(m::mail_search_clear(), move |window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.clear(window, cx);
                        this.focus(window, cx);
                    });
                })
            });
        div()
            .id("settings-find-box")
            .role(Role::ComboBox)
            .aria_label(m::settings_find_placeholder())
            .aria_expanded(menu.is_some())
            .relative()
            .w_full()
            .capture_action(
                cx.listener(|this, _: &MoveUp, window, cx| this.on_step(false, window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveDown, window, cx| this.on_step(true, window, cx)),
            )
            .capture_action(cx.listener(|this, _: &Enter, window, cx| this.on_enter(window, cx)))
            .capture_action(cx.listener(|this, _: &Escape, window, cx| this.on_escape(window, cx)))
            .child(field)
            .child(bounds_of(self.field.clone()))
            .children(menu)
    }
}
