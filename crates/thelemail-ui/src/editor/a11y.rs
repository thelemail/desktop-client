use gpui_kit::{A11ySubtreeBuilder, accesskit};
use thelemail_editor::{BREAK, Outline, Point, Selection};
use unicode_segmentation::UnicodeSegmentation;

const RUN_CHARACTERS: usize = u8::MAX as usize;

struct Run {
    key: u64,
    start: usize,
    text: String,
    lengths: Vec<u8>,
    word_starts: Vec<u8>,
    continues: bool,
}

impl Run {
    fn new(key: u64, start: usize) -> Self {
        Self {
            key,
            start,
            text: String::new(),
            lengths: Vec::new(),
            word_starts: Vec::new(),
            continues: false,
        }
    }

    fn character_index(&self, offset: usize) -> usize {
        let local = offset.saturating_sub(self.start).min(self.text.len());
        let mut bytes = 0;
        for (index, len) in self.lengths.iter().enumerate() {
            if bytes >= local {
                return index;
            }
            bytes += usize::from(*len);
        }
        self.lengths.len()
    }
}

pub struct TextRuns {
    runs: Vec<Run>,
    selection: Option<((usize, usize), (usize, usize))>,
}

impl TextRuns {
    pub fn capture(outline: &Outline, selection: Selection) -> Option<Self> {
        let mut runs: Vec<Run> = Vec::new();
        let count = outline.leaves().len();
        for (leaf_index, leaf) in outline.leaves().iter().enumerate() {
            let key = leaf.key();
            let mut run = Run::new(key, 0);
            let mut was_space = true;
            for (offset, grapheme) in leaf.text().grapheme_indices(true) {
                if grapheme.len() > usize::from(u8::MAX) {
                    return None;
                }
                if run.lengths.len() == RUN_CHARACTERS {
                    run.continues = true;
                    let next = Run::new(key, offset);
                    runs.push(std::mem::replace(&mut run, next));
                }
                let is_space = grapheme.chars().all(char::is_whitespace);
                if was_space && !is_space && offset != 0 {
                    run.word_starts.push(run.lengths.len() as u8);
                }
                was_space = is_space;
                run.text.push_str(grapheme);
                run.lengths.push(grapheme.len() as u8);
                if grapheme == "\n" {
                    let next = Run::new(key, offset + grapheme.len());
                    runs.push(std::mem::replace(&mut run, next));
                }
            }
            if leaf_index + 1 < count {
                run.text.push(BREAK);
                run.lengths.push(1);
            }
            runs.push(run);
        }
        let locate = |point: Point| -> Option<(usize, usize)> {
            let index = runs
                .iter()
                .rposition(|run| run.key == point.key && run.start <= point.offset)?;
            Some((index, runs[index].character_index(point.offset)))
        };
        let selection = locate(selection.anchor).zip(locate(selection.head));
        Some(Self { runs, selection })
    }

    pub fn push(&self, builder: &mut A11ySubtreeBuilder) {
        let ids: Vec<_> = (0..self.runs.len())
            .map(|index| builder.synthetic_node_id(("rich-text-run", index)))
            .collect();
        for (index, run) in self.runs.iter().enumerate() {
            let mut node = accesskit::Node::new(accesskit::Role::TextRun);
            if run.continues {
                node.set_next_on_line(ids[index + 1]);
            }
            if index > 0 && self.runs[index - 1].continues {
                node.set_previous_on_line(ids[index - 1]);
            }
            node.set_value(run.text.as_str());
            node.set_character_lengths(run.lengths.as_slice());
            node.set_word_starts(run.word_starts.as_slice());
            builder.push_child(ids[index], node);
        }
        if let Some(((anchor_run, anchor), (focus_run, focus))) = self.selection {
            builder
                .parent_node()
                .set_text_selection(accesskit::TextSelection {
                    anchor: accesskit::TextPosition {
                        node: ids[anchor_run],
                        character_index: anchor,
                    },
                    focus: accesskit::TextPosition {
                        node: ids[focus_run],
                        character_index: focus,
                    },
                });
        }
    }
}
