use std::ops::Range;

use gpui_kit::{
    App, ElementId, FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString,
    StyledText, Window,
};
use thelemail_i18n::Rich;

use crate::theme::Theme;
use crate::tokens::{ColorToken, FONT_MONO};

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

    pub fn interactive(
        &self,
        id: impl Into<ElementId>,
        theme: &Theme,
        on_link: impl Fn(&'static str, &mut Window, &mut App) + 'static,
    ) -> InteractiveText {
        let links: Vec<_> = self
            .tagged
            .iter()
            .filter(|(_, tag)| LINKS.contains(tag))
            .cloned()
            .collect();
        let ranges = links.iter().map(|(range, _)| range.clone()).collect();
        InteractiveText::new(id, self.styled(theme)).on_click(ranges, move |index, window, cx| {
            if let Some((_, tag)) = links.get(index) {
                on_link(tag, window, cx);
            }
        })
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
