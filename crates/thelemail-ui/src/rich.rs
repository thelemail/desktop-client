use crate::zoom::px;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Bounds, ElementId, FocusHandle, FontStyle, FontWeight, HighlightStyle, InteractiveElement,
    InteractiveText, IntoElement, ParentElement, Pixels, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, StyledText, Window, canvas, div, point, size,
};
use thelemail_i18n::Rich;

use crate::theme::Theme;
use crate::tokens::{ColorToken, FONT_MONO, RADIUS_XS};

const LINKS: [&str; 6] = ["link", "a", "retry", "terms", "privacy", "free"];
const MONO: [&str; 5] = ["mono", "code", "addr", "domain", "address"];
const WORD_JOINER: char = '\u{2060}';

fn unbreakable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        out.push(c);
        if matches!(c, '-' | '/') {
            out.push(WORD_JOINER);
        }
    }
    out
}

pub struct Spans {
    text: SharedString,
    tagged: Vec<(Range<usize>, &'static str)>,
}

impl Spans {
    pub fn new(rich: &Rich) -> Self {
        let mut text = String::new();
        let mut tagged = Vec::new();
        for run in rich.runs() {
            let start = text.len();
            if run.tag.is_some_and(|tag| MONO.contains(&tag)) {
                text.push_str(&unbreakable(&run.text));
            } else {
                text.push_str(&run.text);
            }
            if let Some(tag) = run.tag
                && !run.text.is_empty()
            {
                tagged.push((start..text.len(), tag));
            }
        }
        Self {
            text: text.into(),
            tagged,
        }
    }

    fn highlights(&self, theme: &Theme) -> Vec<(Range<usize>, HighlightStyle)> {
        self.tagged
            .iter()
            .filter_map(|(range, tag)| {
                style(tag, theme)
                    .or_else(|| MONO.contains(tag).then(HighlightStyle::default))
                    .map(|style| (range.clone(), style))
            })
            .collect()
    }

    pub fn styled(&self, theme: &Theme) -> StyledText {
        let highlights = self.highlights(theme);
        let families = self
            .tagged
            .iter()
            .filter(|(_, tag)| MONO.contains(tag))
            .map(|(range, _)| (range.clone(), SharedString::from(FONT_MONO.name)));
        StyledText::new(self.text.clone())
            .with_highlights(highlights)
            .with_font_family_overrides(families)
    }

    pub fn plain(&self) -> SharedString {
        self.text.clone()
    }

    pub fn text(
        &self,
        id: impl Into<ElementId>,
        theme: &Theme,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        div()
            .id(id)
            .role(Role::Label)
            .aria_value(self.text.clone())
            .child(self.styled(theme))
    }

    pub fn interactive(
        &self,
        id: impl Into<ElementId>,
        theme: &Theme,
        on_link: impl Fn(&'static str, &mut Window, &mut App) + 'static,
    ) -> RichLinks {
        RichLinks {
            id: id.into(),
            styled: self.styled(theme),
            text: self.text.clone(),
            links: self
                .tagged
                .iter()
                .filter(|(_, tag)| LINKS.contains(tag))
                .cloned()
                .collect(),
            theme: *theme,
            on_link: Rc::new(on_link),
        }
    }
}

type OnLink = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct RichLinks {
    id: ElementId,
    styled: StyledText,
    text: SharedString,
    links: Vec<(Range<usize>, &'static str)>,
    theme: Theme,
    on_link: OnLink,
}

#[derive(Default)]
struct LinkState {
    focus: Vec<FocusHandle>,
    rects: Rc<RefCell<Vec<Bounds<Pixels>>>>,
}

fn link_rect(
    layout: &gpui_kit::TextLayout,
    range: &Range<usize>,
    origin: gpui_kit::Point<Pixels>,
) -> Option<Bounds<Pixels>> {
    let bounds = layout.bounds();
    let line = layout.line_height();
    let start = layout.position_for_index(range.start)?;
    let end = layout
        .position_for_index(range.end)
        .unwrap_or(point(bounds.right(), start.y));
    let right = if end.y > start.y {
        bounds.right()
    } else {
        end.x
    };
    Some(Bounds::new(
        point(start.x - origin.x, start.y - origin.y),
        size((right - start.x).max(px(1.0)), line),
    ))
}

impl RenderOnce for RichLinks {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.links.len();
        let state = window.use_keyed_state(
            ElementId::NamedChild(self.id.clone().into(), "links".into()),
            cx,
            |_, _| LinkState::default(),
        );
        state.update(cx, |state, cx| {
            state.focus.resize_with(count, || cx.focus_handle());
        });
        let (focus, rects) = {
            let state = state.read(cx);
            (state.focus.clone(), state.rects.clone())
        };
        let shown = rects.borrow().clone();
        let layout = self.styled.layout().clone();
        let ring = self.theme.color(ColorToken::FocusRing);
        let width = self.theme.ring();
        let keyboard = window.last_input_was_keyboard();
        let ranges: Vec<_> = self.links.iter().map(|(range, _)| range.clone()).collect();
        let tags: Vec<_> = self.links.iter().map(|(_, tag)| *tag).collect();
        let on_text = self.on_link.clone();
        let text = InteractiveText::new(
            ElementId::NamedChild(self.id.clone().into(), "text".into()),
            self.styled,
        )
        .on_click(ranges.clone(), move |index, window, cx| {
            if let Some(tag) = tags.get(index) {
                on_text(tag, window, cx);
            }
        });
        let measure = {
            let rects = rects.clone();
            let ranges = ranges.clone();
            canvas(
                move |bounds, window, _| {
                    let next: Vec<_> = ranges
                        .iter()
                        .filter_map(|range| link_rect(&layout, range, bounds.origin))
                        .collect();
                    if *rects.borrow() != next {
                        *rects.borrow_mut() = next;
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let nodes: Vec<_> = self
            .links
            .iter()
            .enumerate()
            .filter_map(|(i, (range, tag))| {
                let rect = shown.get(i).copied()?;
                let handle = focus.get(i)?.clone();
                let label = SharedString::from(self.text[range.clone()].to_owned());
                let on_link = self.on_link.clone();
                let tag = *tag;
                let ringed = keyboard && handle.is_focused(window);
                Some(
                    div()
                        .id(ElementId::NamedChild(
                            self.id.clone().into(),
                            format!("link-{i}").into(),
                        ))
                        .track_focus(&handle.tab_index(0))
                        .role(Role::Link)
                        .aria_label(label)
                        .absolute()
                        .left(rect.origin.x)
                        .top(rect.origin.y)
                        .w(rect.size.width)
                        .h(rect.size.height)
                        .cursor_pointer()
                        .rounded(px(RADIUS_XS))
                        .when(ringed, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(-width))
                                    .left(px(-width))
                                    .right(px(-width))
                                    .bottom(px(-width))
                                    .rounded(px(RADIUS_XS + width))
                                    .border(px(width))
                                    .border_color(ring),
                            )
                        })
                        .on_click(move |_, window, cx| on_link(tag, window, cx)),
                )
            })
            .collect();
        div()
            .id(self.id)
            .relative()
            .child(text)
            .child(measure)
            .children(nodes)
    }
}

fn style(tag: &str, theme: &Theme) -> Option<HighlightStyle> {
    match tag {
        "b" | "strong" => Some(HighlightStyle {
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        }),
        "i" => Some(HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        }),
        tag if LINKS.contains(&tag) => Some(HighlightStyle {
            color: Some(theme.color(ColorToken::Link)),
            ..Default::default()
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, ThemeChoice};

    #[test]
    fn a_mono_span_gets_its_own_run_so_the_font_override_applies() {
        let theme = Theme {
            choice: ThemeChoice::Light,
            appearance: Appearance::Light,
            display: Default::default(),
        };
        let rich = thelemail_i18n::Rich::parse("Code for <addr>ada@thelemail.test</addr> now");
        let spans = Spans::new(&rich);
        let ranges: Vec<_> = spans
            .highlights(&theme)
            .into_iter()
            .map(|(r, _)| r)
            .collect();
        assert_eq!(ranges, vec![9..27]);
        assert_eq!(&spans.text[9..27], "ada@thelemail.test");
    }

    #[test]
    fn an_address_never_breaks_at_its_hyphen() {
        let rich = thelemail_i18n::Rich::parse("For <addr>the103-second@x.test</addr> - now");
        let spans = Spans::new(&rich);
        assert!(spans.text.contains("the103-\u{2060}second@x.test"));
        assert!(spans.text.ends_with(" - now"));
    }
}
