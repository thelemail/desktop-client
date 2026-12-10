use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    Role, StatefulInteractiveElement as _, Styled, Subscription, Text, Window, accesskit, div,
};
use thelemail_i18n::m;
use thelemail_render::{count_matches, visible_text};
use thelemail_ui::a11y::A11yStateExt as _;
use thelemail_ui::button::{Button, Size};
use thelemail_ui::field::FieldSize;
use thelemail_ui::field::SearchField;
use thelemail_ui::icons::IconName;
use thelemail_ui::theme::Theme;
use thelemail_ui::tokens::{ColorToken, FONT_MONO};
use thelemail_ui::zoom::px;

use super::Reader;
use super::surface::SurfaceKey;
use super::web_body;
use crate::language;

#[derive(Debug, Clone, PartialEq)]
enum Hit {
    Blitz(SurfaceKey, usize),
    Web(SurfaceKey),
}

pub struct FindBar {
    pub input: Entity<InputState>,
    query: String,
    hits: Vec<Hit>,
    current: Option<usize>,
    seq: u64,
    searching: bool,
    _sub: Subscription,
}

impl Reader {
    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_none() {
            return;
        }
        if self.find.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(m::desktop_find_placeholder()));
            language::follow(&input, window, cx, |i, window, cx| {
                i.set_placeholder(m::desktop_find_placeholder(), window, cx)
            });
            let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::Change => this.run_find(window, cx),
                    InputEvent::PressEnter { shift, .. } => this.step_find(!shift, window, cx),
                    _ => {}
                }
            });
            self.find = Some(FindBar {
                input,
                query: String::new(),
                hits: Vec::new(),
                current: None,
                seq: 0,
                searching: false,
                _sub: sub,
            });
        }
        if let Some(bar) = &self.find {
            bar.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_none() {
            return;
        }
        for key in self.blitz_keys() {
            if let Some(view) = self.blitz(&key) {
                view.matches.clear();
                view.current = None;
            }
        }
        window.focus(&self.heading, cx);
        cx.notify();
    }

    fn surface_order(&self) -> Vec<SurfaceKey> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        self.visible_bodies()
            .into_iter()
            .flat_map(|id| [SurfaceKey::main(&id), SurfaceKey::quoted(&id)])
            .filter(|key| open.surfaces.contains_key(key))
            .collect()
    }

    pub(super) fn run_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        let query = bar.input.read(cx).value().trim().to_owned();
        bar.query = query.clone();
        bar.seq += 1;
        bar.searching = !query.is_empty();
        let seq = bar.seq;
        let mut blitz = Vec::new();
        let mut web = Vec::new();
        for key in self.surface_order() {
            if let Some(view) = self.blitz(&key) {
                view.matches.clear();
                view.current = None;
                if let Some(body) = view.body().cloned() {
                    blitz.push((key, body));
                }
            } else if let Some(slot) = self.web_slot(&key) {
                web.push((key, slot.src().to_owned()));
            }
        }
        let order = self.surface_order();
        if query.is_empty() {
            if let Some(bar) = self.find.as_mut() {
                bar.hits.clear();
                bar.current = None;
            }
            cx.notify();
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut found = Vec::new();
            for (key, body) in blitz {
                found.push((key, Some(body.find(query.clone()).await), 0));
            }
            let needle = query.clone();
            let counts = cx
                .background_executor()
                .spawn(async move {
                    web.into_iter()
                        .map(|(key, src)| {
                            let count = count_matches(&visible_text(&src), &needle);
                            (key, count)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            for (key, count) in counts {
                found.push((key, None, count));
            }
            let _ = this.update_in(cx, |reader, window, cx| {
                if reader.find.as_ref().is_none_or(|bar| bar.seq != seq) {
                    return;
                }
                let mut hits = Vec::new();
                for key in &order {
                    let Some((_, matches, count)) = found.iter().find(|(k, _, _)| k == key) else {
                        continue;
                    };
                    match matches {
                        Some(matches) => {
                            hits.extend((0..matches.len()).map(|at| Hit::Blitz(key.clone(), at)));
                            if let Some(view) = reader.blitz(key) {
                                view.matches = matches.clone();
                            }
                        }
                        None => hits.extend((0..*count).map(|_| Hit::Web(key.clone()))),
                    }
                }
                if let Some(bar) = reader.find.as_mut() {
                    bar.searching = false;
                    bar.current = (!hits.is_empty()).then_some(0);
                    bar.hits = hits;
                }
                reader.show_hit(false, window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn step_find(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        if bar.hits.is_empty() {
            return;
        }
        let len = bar.hits.len();
        let at = bar.current.unwrap_or(0);
        bar.current = Some(if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        });
        self.show_hit(!forward, window, cx);
    }

    fn show_hit(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_ref() else {
            return;
        };
        let Some(hit) = bar.current.and_then(|at| bar.hits.get(at)).cloned() else {
            return;
        };
        let query = bar.query.clone();
        for key in self.blitz_keys() {
            if let Some(view) = self.blitz(&key) {
                view.current = match &hit {
                    Hit::Blitz(k, at) if *k == key => Some(*at),
                    _ => None,
                };
            }
        }
        match hit {
            Hit::Blitz(key, at) => {
                let target = self.blitz(&key).and_then(|view| {
                    let rect = view.matches.get(at)?.rects.first().copied()?;
                    Some((view.top_in_window()? + px(rect.y), rect.height))
                });
                if let Some((top, height)) = target {
                    self.scroll_into_view(top, height, cx);
                }
            }
            Hit::Web(key) => {
                let top = self.web_slot(&key).and_then(|slot| slot.top_in_window());
                if let Some(top) = top {
                    self.scroll_into_view(top, 1.0, cx);
                }
                web_body::find(self, &query, backwards, window, cx);
            }
        }
        cx.notify();
    }
}

pub fn bar(reader: &mut Reader, theme: Theme, cx: &mut Context<Reader>) -> Option<AnyElement> {
    let bar = reader.find.as_ref()?;
    let c = |t| theme.color(t);
    let status = match (bar.query.is_empty(), bar.searching, bar.current) {
        (true, _, _) | (_, true, _) => String::new(),
        (false, false, None) => m::mail_no_matches().to_owned(),
        (false, false, Some(at)) => m::desktop_find_count(at + 1, bar.hits.len()),
    };
    let has_hits = !bar.hits.is_empty();
    let this = cx.entity().downgrade();
    let (next, prev, close) = (this.clone(), this.clone(), this);
    Some(
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(12.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(c(ColorToken::BorderSoft))
            .bg(c(ColorToken::Bg))
            .key_context("BodyFind")
            .child(
                div().flex_1().min_w_0().max_w(px(360.0)).child(
                    SearchField::new("reader-find", &bar.input)
                        .size(FieldSize::Sm)
                        .label(m::desktop_find_placeholder())
                        .theme(theme),
                ),
            )
            .child(
                div()
                    .id("reader-find-status")
                    .role(Role::Status)
                    .min_w(px(64.0))
                    .font_family(FONT_MONO.name)
                    .text_size(px(11.5 * FONT_MONO.size_adjust))
                    .text_color(c(ColorToken::FgMuted))
                    .when(!status.is_empty(), |el| {
                        el.child(Text::new("text".into(), status.into()))
                    })
                    .a11y_state(false, false)
                    .live(accesskit::Live::Polite),
            )
            .child(
                Button::new("reader-find-prev")
                    .ghost()
                    .size(Size::Sm)
                    .icon(IconName::ChevronUp)
                    .tooltip(m::desktop_find_previous())
                    .accessibility_label(m::desktop_find_previous())
                    .disabled(!has_hits)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        prev.update(cx, |r, cx| r.step_find(false, window, cx)).ok();
                    }),
            )
            .child(
                Button::new("reader-find-next")
                    .ghost()
                    .size(Size::Sm)
                    .icon(IconName::ChevronDown)
                    .tooltip(m::desktop_find_next())
                    .accessibility_label(m::desktop_find_next())
                    .disabled(!has_hits)
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        next.update(cx, |r, cx| r.step_find(true, window, cx)).ok();
                    }),
            )
            .child(
                Button::new("reader-find-close")
                    .ghost()
                    .size(Size::Sm)
                    .icon(IconName::Xmark)
                    .tooltip(m::common_close())
                    .accessibility_label(m::common_close())
                    .theme(theme)
                    .on_click(move |_, window, cx| {
                        close.update(cx, |r, cx| r.close_find(window, cx)).ok();
                    }),
            )
            .into_any_element(),
    )
}
