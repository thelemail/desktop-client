use crate::zoom::px;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::text::editor_host::{Caret, LeafGeometry};
use gpui_kit::{App, AppContext as _, Context, Global, Pixels, Point, Task, point};
use thelemail_editor::spell::{Language, SpellLeaf, choose_tag, detect, flagged, spell_leaves};

use super::view::RichEditor;

const DEBOUNCE: Duration = Duration::from_millis(300);
const MAX_PER_LEAF: usize = 64;
const MAX_SUGGESTIONS: usize = 5;
const SAMPLE_CHARS: usize = 4000;

pub trait SpellChecker: Send + Sync + 'static {
    fn check(&self, text: &str, language: &str) -> Vec<Range<usize>>;
    fn suggest(&self, word: &str, language: &str) -> Vec<String>;
    fn learn(&self, word: &str, language: &str);
}

#[derive(Clone)]
struct SpellGlobal {
    checker: Arc<dyn SpellChecker>,
    preferred: Arc<Vec<String>>,
}

impl Global for SpellGlobal {}

pub fn set_spell_checker(cx: &mut App, checker: impl SpellChecker, preferred: Vec<String>) {
    cx.set_global(SpellGlobal {
        checker: Arc::new(checker),
        preferred: Arc::new(preferred),
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Misspelling {
    pub range: Range<usize>,
    pub word: String,
    pub language: String,
    pub suggestions: Vec<String>,
}

struct Checked {
    hash: u64,
    items: Vec<Misspelling>,
}

#[derive(Default)]
pub(super) struct Spell {
    checked: HashMap<u64, Checked>,
    ignored: HashSet<String>,
    task: Option<Task<()>>,
    pub(super) target: Option<(u64, Misspelling)>,
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

struct Job {
    leaf: SpellLeaf,
    hash: u64,
}

fn run(
    checker: &dyn SpellChecker,
    preferred: &[String],
    fallback: Language,
    sample: &str,
    jobs: Vec<Job>,
) -> Vec<(u64, Checked)> {
    let document = detect(sample);
    let mut guesses: HashMap<(String, String), Vec<String>> = HashMap::new();
    jobs.into_iter()
        .map(|Job { leaf, hash }| {
            let language = choose_tag(&leaf.text, document, fallback, preferred);
            let items = checker
                .check(&leaf.text, &language)
                .into_iter()
                .filter(|range| flagged(&leaf, range))
                .take(MAX_PER_LEAF)
                .map(|range| {
                    let word = leaf.text[range.clone()].to_owned();
                    let suggestions = guesses
                        .entry((word.clone(), language.clone()))
                        .or_insert_with(|| {
                            let mut list = checker.suggest(&word, &language);
                            list.truncate(MAX_SUGGESTIONS);
                            list
                        })
                        .clone();
                    Misspelling {
                        range,
                        word,
                        language: language.clone(),
                        suggestions,
                    }
                })
                .collect();
            (leaf.key, Checked { hash, items })
        })
        .collect()
}

pub(super) fn segments(
    geometry: &LeafGeometry,
    text: &str,
    range: Range<usize>,
) -> Vec<(Point<Pixels>, Pixels)> {
    let mut out = Vec::new();
    let mut row = geometry.position_for_index(range.start);
    let mut boundaries = text
        .get(range.clone())
        .map(|slice| {
            slice
                .char_indices()
                .skip(1)
                .map(|(i, _)| range.start + i)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    boundaries.push(range.end);
    for index in boundaries {
        let end = geometry.position_for_caret(Caret::upstream(index));
        if (end.y - row.y).abs() >= px(1.) {
            out.push((row, end.x - row.x));
            row = geometry.position_for_index(index);
            continue;
        }
        if index == range.end {
            out.push((row, end.x - row.x));
        }
    }
    out.retain(|(_, width)| *width > px(0.));
    out
}

impl RichEditor {
    pub(super) fn schedule_spell(&mut self, cx: &mut Context<Self>) {
        let Some(global) = cx.try_global::<SpellGlobal>().cloned() else {
            return;
        };
        self.spell.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let Ok((jobs, sample)) = this.update(cx, |this, _| this.spell_jobs()) else {
                return;
            };
            if jobs.is_empty() {
                return;
            }
            let fallback = Language::parse(thelemail_i18n::locale().code()).unwrap_or(Language::En);
            let results = cx
                .background_spawn(async move {
                    run(
                        global.checker.as_ref(),
                        &global.preferred,
                        fallback,
                        &sample,
                        jobs,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.spell.checked.extend(results);
                cx.notify();
            })
            .ok();
        }));
    }

    fn spell_jobs(&mut self) -> (Vec<Job>, String) {
        let leaves = spell_leaves(self.editor.doc(), self.editor.outline());
        let live: HashSet<u64> = leaves.iter().map(|leaf| leaf.key).collect();
        self.spell.checked.retain(|key, _| live.contains(key));
        let mut sample = String::new();
        for leaf in &leaves {
            if sample.len() >= SAMPLE_CHARS {
                break;
            }
            sample.push_str(&leaf.text);
            sample.push('\n');
        }
        let jobs = leaves
            .into_iter()
            .filter_map(|leaf| {
                let hash = hash(&leaf.text);
                let fresh = self
                    .spell
                    .checked
                    .get(&leaf.key)
                    .is_some_and(|checked| checked.hash == hash);
                (!fresh).then_some(Job { leaf, hash })
            })
            .collect();
        (jobs, sample)
    }

    fn visible_misspellings(&self, key: u64) -> Vec<&Misspelling> {
        let Some(checked) = self.spell.checked.get(&key).filter(|c| !c.items.is_empty()) else {
            return Vec::new();
        };
        let Some(leaf) = self.editor.outline().by_key(key) else {
            return Vec::new();
        };
        let text = leaf.text();
        let dirty = hash(text) != checked.hash;
        let head = self.editor.selection().head;
        let marked = self.editor.marked_point_range();
        checked
            .items
            .iter()
            .filter(|item| !self.spell.ignored.contains(&item.word))
            .filter(|item| text.get(item.range.clone()) == Some(item.word.as_str()))
            .filter(|item| {
                !(dirty
                    && head.key == key
                    && item.range.start <= head.offset
                    && head.offset <= item.range.end)
            })
            .filter(|item| {
                !marked.is_some_and(|(a, b)| {
                    a.key == key && a.offset < item.range.end && item.range.start < b.offset
                })
            })
            .collect()
    }

    pub(super) fn spell_lines(&self) -> Vec<(Point<Pixels>, Pixels)> {
        let mut out = Vec::new();
        for (key, geometry) in &self.geometry {
            let Some(leaf) = self.editor.outline().by_key(*key) else {
                continue;
            };
            let line = geometry.line_height();
            for item in self.visible_misspellings(*key) {
                for (origin, width) in segments(geometry, leaf.text(), item.range.clone()) {
                    out.push((point(origin.x, origin.y + line - px(5.)), width));
                }
            }
        }
        out
    }

    pub(super) fn spell_target_at(&mut self, key: u64, offset: usize) {
        self.spell.target = self
            .visible_misspellings(key)
            .into_iter()
            .find(|item| item.range.start <= offset && offset <= item.range.end)
            .cloned()
            .map(|item| (key, item));
    }

    pub(super) fn replace_misspelling(&mut self, suggestion: &str, cx: &mut Context<Self>) {
        let Some((key, item)) = self.spell.target.take() else {
            return;
        };
        let still = self
            .editor
            .outline()
            .by_key(key)
            .and_then(|leaf| leaf.text().get(item.range.clone()))
            == Some(item.word.as_str());
        if !still {
            return;
        }
        let a = thelemail_editor::Point::new(key, item.range.start);
        let b = thelemail_editor::Point::new(key, item.range.end);
        self.edit(cx, |editor| {
            editor.set_selection(thelemail_editor::Selection::new(a, b));
            editor.insert_text(suggestion);
        });
    }

    pub(super) fn ignore_misspelling(&mut self, cx: &mut Context<Self>) {
        if let Some((_, item)) = self.spell.target.take() {
            self.spell.ignored.insert(item.word);
            cx.notify();
        }
    }

    pub(super) fn learn_misspelling(&mut self, cx: &mut Context<Self>) {
        let Some((_, item)) = self.spell.target.take() else {
            return;
        };
        if let Some(global) = cx.try_global::<SpellGlobal>().cloned() {
            let word = item.word.clone();
            let language = item.language.clone();
            cx.background_spawn(async move { global.checker.learn(&word, &language) })
                .detach();
        }
        for checked in self.spell.checked.values_mut() {
            checked.items.retain(|other| other.word != item.word);
        }
        cx.notify();
    }
}
