use std::time::{Duration, Instant};

use gpui_kit::{
    AnyElement, App, ElementId, Hsla, IntoElement, ParentElement, SharedString, Styled, TextRun,
    Window, div, font,
};

use crate::icons::{IconName, glyph};
use crate::motion::{LINEAR, mix, progress};
use crate::spinner::Spinner;
use crate::text::bundled_weight;
use crate::tokens::FONT_SANS;
use crate::zoom::{px, unzoom};

const LEAVE: Duration = Duration::from_millis(100);
const ENTER: Duration = Duration::from_millis(160);
const FIELD_PAD: f32 = 7.0;
const FIELD_GAP: f32 = 5.0;
const FIELD_ICON: f32 = 15.0;
const FIELD_FONT: f32 = 12.5;
const FIELD_WEIGHT: f32 = 560.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Spinner,
    Icon(IconName),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub label: SharedString,
    pub mark: Option<Mark>,
    pub state: usize,
    pub words: bool,
    pub bg: Hsla,
    pub edge: Hsla,
    pub fg: Hsla,
    pub icon: Hsla,
    pub width: f32,
}

impl Content {
    pub fn fitted(mut self, siblings: &[&str], window: &Window) -> Self {
        let words = siblings
            .iter()
            .copied()
            .chain([self.label.as_ref()])
            .map(|label| breadth(label, window))
            .fold(0.0, f32::max);
        self.width = words + FIELD_ICON + FIELD_GAP + FIELD_PAD * 2.0;
        self
    }

    fn turns_into(&self, next: &Self) -> bool {
        self.state != next.state
            || self.mark != next.mark
            || (next.words && self.label != next.label)
    }
}

fn breadth(label: &str, window: &Window) -> f32 {
    let mut font = font(FONT_SANS.name);
    font.weight = bundled_weight(FIELD_WEIGHT);
    let run = TextRun {
        len: label.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let size = px(FIELD_FONT * FONT_SANS.size_adjust);
    let line = window
        .text_system()
        .shape_line(label.to_owned().into(), size, &[run], None);
    unzoom(line.width).ceil()
}

#[derive(Debug, Clone)]
struct Leaving {
    content: Content,
    words: f32,
    mark: f32,
    width: f32,
}

#[derive(Debug, Clone)]
struct Change {
    shown: Content,
    leaving: Option<Leaving>,
    since: Instant,
    arrived: Option<Instant>,
}

#[derive(Debug, Clone, PartialEq)]
struct Frame {
    content: Content,
    words: f32,
    mark: f32,
    width: f32,
    field: f32,
    moving: bool,
}

impl Change {
    fn new(shown: Content, now: Instant) -> Self {
        let arrived = (shown.mark == Some(Mark::Spinner)).then_some(now);
        Self {
            shown,
            leaving: None,
            since: now,
            arrived,
        }
    }

    fn turn(&mut self, next: Content, reduce: bool, now: Instant) {
        if reduce {
            *self = Self {
                arrived: None,
                ..Self::new(next, now)
            };
            return;
        }
        if self.shown.turns_into(&next) {
            let gone = now.saturating_duration_since(self.since) >= LEAVE;
            if self.leaving.is_none() || gone {
                let frame = self.frame(now);
                self.leaving = Some(Leaving {
                    width: frame.width,
                    content: frame.content,
                    words: frame.words,
                    mark: frame.mark,
                });
                self.since = now;
            }
        }
        self.shown = next;
    }

    fn frame(&self, now: Instant) -> Frame {
        let field = self.arrived.map_or(1.0, |at| {
            progress(
                now.saturating_duration_since(at),
                Duration::ZERO,
                ENTER,
                LINEAR,
            )
        });
        let still = |content: Content| Frame {
            width: content.width,
            content,
            words: 1.0,
            mark: 1.0,
            field,
            moving: field < 1.0,
        };
        let Some(old) = &self.leaving else {
            return still(self.shown.clone());
        };
        let elapsed = now.saturating_duration_since(self.since);
        let whole = progress(elapsed, Duration::ZERO, LEAVE + ENTER, LINEAR);
        if whole >= 1.0 {
            return still(self.shown.clone());
        }
        let stays = old.content.mark == self.shown.mark;
        let kept = old.mark + (1.0 - old.mark) * whole;
        if elapsed < LEAVE {
            let left = 1.0 - progress(elapsed, Duration::ZERO, LEAVE, LINEAR);
            return Frame {
                content: old.content.clone(),
                words: old.words * left,
                mark: if stays { kept } else { old.mark * left },
                width: old.width,
                field,
                moving: true,
            };
        }
        let come = progress(elapsed, LEAVE, ENTER, LINEAR);
        Frame {
            content: Content {
                bg: mix(old.content.bg, self.shown.bg, come),
                edge: mix(old.content.edge, self.shown.edge, come),
                ..self.shown.clone()
            },
            words: come,
            mark: if stays { kept } else { come },
            width: old.width + (self.shown.width - old.width) * come,
            field,
            moving: true,
        }
    }
}

pub struct Shown {
    id: ElementId,
    frame: Frame,
}

pub fn change(id: &ElementId, next: Content, window: &mut Window, cx: &mut App) -> Shown {
    let now = cx.background_executor().now();
    let reduce = cx.reduce_motion();
    let id = ElementId::NamedChild(id.clone().into(), "change".into());
    let state = window.use_keyed_state(id.clone(), cx, |_, _| Change::new(next.clone(), now));
    let frame = state.update(cx, |change, _| {
        change.turn(next, reduce, now);
        change.frame(now)
    });
    if frame.moving {
        window.request_animation_frame();
    }
    Shown { id, frame }
}

impl Shown {
    pub fn bg(&self) -> Hsla {
        self.frame.content.bg
    }

    pub fn edge(&self) -> Hsla {
        self.frame.content.edge
    }

    pub fn opacity(&self) -> f32 {
        self.frame.field
    }

    pub fn mark(&self, size: f32) -> Option<AnyElement> {
        let color = self.frame.content.icon;
        let mark = match self.frame.content.mark? {
            Mark::Spinner => Spinner::new(
                ElementId::NamedChild(self.id.clone().into(), "spinner".into()),
                size,
                color,
            )
            .into_any_element(),
            Mark::Icon(name) => glyph(name, px(size), color).into_any_element(),
        };
        Some(
            div()
                .flex_none()
                .size(px(size))
                .opacity(self.frame.mark)
                .child(mark)
                .into_any_element(),
        )
    }

    pub fn words(&self) -> AnyElement {
        div()
            .text_color(self.frame.content.fg)
            .opacity(self.frame.words)
            .child(self.frame.content.label.clone())
            .into_any_element()
    }

    pub fn field(&self) -> AnyElement {
        div()
            .flex()
            .justify_end()
            .h_full()
            .w(px(self.frame.width))
            .overflow_hidden()
            .font_family(FONT_SANS.name)
            .font_weight(bundled_weight(FIELD_WEIGHT))
            .text_size(px(FIELD_FONT * FONT_SANS.size_adjust))
            .line_height(px(18.0))
            .whitespace_nowrap()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(self.frame.content.width))
                    .px(px(FIELD_PAD))
                    .gap(px(FIELD_GAP))
                    .children(self.mark(FIELD_ICON))
                    .child(self.words()),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::hsla;

    use super::*;

    fn content(label: &'static str, mark: Mark, state: usize) -> Content {
        let tint = hsla(state as f32 / 10.0, 0.5, 0.5, 1.0);
        Content {
            label: label.into(),
            mark: Some(mark),
            state,
            words: true,
            bg: tint,
            edge: tint,
            fg: tint,
            icon: tint,
            width: label.len() as f32,
        }
    }

    fn fetching() -> Content {
        content("Fetching", Mark::Spinner, 1)
    }

    fn decrypting() -> Content {
        content("Decrypting", Mark::Spinner, 1)
    }

    fn verified() -> Content {
        content("Verified", Mark::Icon(IconName::Secure), 2)
    }

    fn settled(first: Content) -> (Change, Instant) {
        let start = Instant::now();
        (Change::new(first, start), start + Duration::from_secs(1))
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_waiting_field_fades_in_and_a_ready_result_is_simply_there() {
        let now = Instant::now();
        assert_eq!(Change::new(fetching(), now).frame(now).field, 0.0);
        let ready = Change::new(verified(), now).frame(now);
        assert_eq!(ready.field, 1.0);
        assert!(!ready.moving);
    }

    #[test]
    fn words_swap_while_the_spinner_keeps_turning() {
        let (mut change, now) = settled(fetching());
        change.turn(decrypting(), false, now);
        let out = change.frame(now + ms(50));
        assert_eq!(out.content.label, "Fetching");
        assert!((out.words - 0.5).abs() < 0.01);
        assert_eq!(out.mark, 1.0);
        let back = change.frame(now + ms(180));
        assert_eq!(back.content.label, "Decrypting");
        assert!((back.words - 0.5).abs() < 0.01);
        assert_eq!(back.mark, 1.0);
        assert!(!change.frame(now + ms(260)).moving);
    }

    #[test]
    fn the_fill_waits_for_the_old_words_to_leave() {
        let (mut change, now) = settled(fetching());
        change.turn(verified(), false, now);
        let out = change.frame(now + ms(99));
        assert_eq!(out.content.bg, fetching().bg);
        assert_eq!(out.content.mark, Some(Mark::Spinner));
        assert!(out.mark < 0.02);
        let back = change.frame(now + ms(100));
        assert_eq!(back.content.mark, Some(Mark::Icon(IconName::Secure)));
        assert_eq!(back.mark, 0.0);
        assert_eq!(change.frame(now + ms(260)).content, verified());
    }

    #[test]
    fn the_width_follows_the_content_once_the_old_words_are_gone() {
        let (mut change, now) = settled(fetching());
        let long = Content {
            width: 28.0,
            ..verified()
        };
        change.turn(long, false, now);
        assert_eq!(change.frame(now + ms(90)).width, 8.0);
        assert!((change.frame(now + ms(180)).width - 18.0).abs() < 0.1);
        assert_eq!(change.frame(now + ms(260)).width, 28.0);
    }

    #[test]
    fn a_result_during_a_swap_replaces_the_words_nobody_saw() {
        let (mut change, now) = settled(fetching());
        change.turn(decrypting(), false, now);
        change.turn(verified(), false, now + ms(60));
        assert_eq!(change.frame(now + ms(90)).content.label, "Fetching");
        assert_eq!(change.frame(now + ms(120)).content.label, "Verified");
    }

    #[test]
    fn a_result_halfway_in_fades_out_what_is_visible() {
        let (mut change, now) = settled(fetching());
        change.turn(decrypting(), false, now);
        let turned = now + ms(180);
        change.turn(verified(), false, turned);
        let first = change.frame(turned);
        assert_eq!(first.content.label, "Decrypting");
        assert!((first.words - 0.5).abs() < 0.01);
        assert_eq!(first.mark, 1.0);
    }

    #[test]
    fn a_theme_change_and_a_new_count_do_not_animate() {
        let (mut change, now) = settled(verified());
        let dark = Content {
            bg: hsla(0.9, 0.1, 0.1, 1.0),
            ..verified()
        };
        change.turn(dark.clone(), false, now);
        assert_eq!(change.frame(now).content, dark);
        let count = |label: &'static str| Content {
            words: false,
            ..content(label, Mark::Spinner, 1)
        };
        let (mut change, now) = settled(count("4"));
        change.turn(count("5"), false, now);
        assert_eq!(change.frame(now).content.label, "5");
    }

    #[test]
    fn reduced_motion_switches_at_once() {
        let (mut change, now) = settled(fetching());
        change.turn(verified(), true, now);
        let frame = change.frame(now);
        assert_eq!(frame.content, verified());
        assert!(!frame.moving);
    }
}
