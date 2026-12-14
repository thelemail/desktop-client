use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use tokenizers::models::unigram::UnigramTrainer;
use tokenizers::{Model, Result, Token};

const UNK_PENALTY: f64 = 10.0;

pub struct CompactUnigram {
    arena: Vec<u8>,
    starts: Vec<u32>,
    ids: Vec<u32>,
    entry_of: Vec<u32>,
    scores: Vec<f64>,
    unk_id: u32,
    min_score: f64,
}

#[derive(Debug, thiserror::Error)]
pub enum UnigramError {
    #[error("empty vocabulary")]
    Empty,
    #[error("unknown token id outside the vocabulary")]
    Unk,
    #[error("vocabulary too large")]
    TooLarge,
}

impl CompactUnigram {
    pub fn new(
        vocab: Vec<(String, f64)>,
        unk_id: usize,
    ) -> std::result::Result<Self, UnigramError> {
        if vocab.is_empty() {
            return Err(UnigramError::Empty);
        }
        if unk_id >= vocab.len() {
            return Err(UnigramError::Unk);
        }
        let n = u32::try_from(vocab.len()).map_err(|_| UnigramError::TooLarge)?;
        let mut min_score = f64::INFINITY;
        let mut scores = Vec::with_capacity(vocab.len());
        for (_, score) in &vocab {
            if *score < min_score {
                min_score = *score;
            }
            scores.push(*score);
        }
        let mut order: Vec<u32> = (0..n).collect();
        order.sort_by(|&a, &b| {
            vocab[a as usize]
                .0
                .as_bytes()
                .cmp(vocab[b as usize].0.as_bytes())
                .then(a.cmp(&b))
        });
        let mut kept: Vec<u32> = Vec::with_capacity(order.len());
        for id in order {
            match kept.last_mut() {
                Some(last) if vocab[*last as usize].0 == vocab[id as usize].0 => *last = id,
                _ => kept.push(id),
            }
        }
        let total: usize = kept.iter().map(|&id| vocab[id as usize].0.len()).sum();
        let mut arena = Vec::with_capacity(total);
        let mut starts = Vec::with_capacity(kept.len() + 1);
        let mut entry_of = vec![u32::MAX; vocab.len()];
        for (entry, &id) in kept.iter().enumerate() {
            starts.push(u32::try_from(arena.len()).map_err(|_| UnigramError::TooLarge)?);
            arena.extend_from_slice(vocab[id as usize].0.as_bytes());
            entry_of[id as usize] = entry as u32;
        }
        starts.push(u32::try_from(arena.len()).map_err(|_| UnigramError::TooLarge)?);
        for (id, (token, _)) in vocab.iter().enumerate() {
            if entry_of[id] == u32::MAX {
                let at = kept
                    .binary_search_by(|&k| vocab[k as usize].0.as_bytes().cmp(token.as_bytes()))
                    .map_err(|_| UnigramError::Empty)?;
                entry_of[id] = at as u32;
            }
        }
        Ok(Self {
            arena,
            starts,
            ids: kept,
            entry_of,
            scores,
            unk_id: unk_id as u32,
            min_score,
        })
    }

    fn piece(&self, entry: usize) -> &[u8] {
        &self.arena[self.starts[entry] as usize..self.starts[entry + 1] as usize]
    }

    fn find(&self, token: &[u8]) -> Option<usize> {
        let (mut lo, mut hi) = (0, self.ids.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            match self.piece(mid).cmp(token) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    fn prefixes(&self, text: &[u8], mut each: impl FnMut(usize, u32)) {
        let (mut lo, mut hi) = (0, self.ids.len());
        for (depth, &byte) in text.iter().enumerate() {
            let first = lo + self.span(lo, hi, depth, |b| b < Some(byte));
            let end = lo + self.span(lo, hi, depth, |b| b <= Some(byte));
            if first >= end {
                return;
            }
            lo = first;
            hi = end;
            if self.piece(lo).len() == depth + 1 {
                each(depth + 1, self.ids[lo]);
            }
        }
    }

    fn span(
        &self,
        lo: usize,
        hi: usize,
        depth: usize,
        before: impl Fn(Option<u8>) -> bool,
    ) -> usize {
        let (mut a, mut b) = (0, hi - lo);
        while a < b {
            let mid = (a + b) / 2;
            if before(self.piece(lo + mid).get(depth).copied()) {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        a
    }

    fn encode(&self, sentence: &str) -> Vec<(usize, usize, u32)> {
        let bytes = sentence.as_bytes();
        let size = bytes.len();
        let unk_score = self.min_score - UNK_PENALTY;
        let mut best: Vec<(u32, f64, Option<usize>)> = vec![(0, 0.0, None); size + 1];
        let mut at = 0;
        while at < size {
            let here = best[at].1;
            let width = sentence[at..].chars().next().map_or(1, char::len_utf8);
            let mut single = false;
            self.prefixes(&bytes[at..], |len, id| {
                let candidate = self.scores[id as usize] + here;
                let node = &mut best[at + len];
                if node.2.is_none() || candidate > node.1 {
                    *node = (id, candidate, Some(at));
                }
                if len == width {
                    single = true;
                }
            });
            if !single {
                let candidate = unk_score + here;
                let node = &mut best[at + width];
                if node.2.is_none() || candidate > node.1 {
                    *node = (self.unk_id, candidate, Some(at));
                }
            }
            at += width;
        }
        let mut out = Vec::new();
        let mut end = size;
        let mut fused: Option<usize> = None;
        while end > 0 {
            let (id, _, start) = best[end];
            let start = start.unwrap_or(0);
            if id == self.unk_id {
                fused.get_or_insert(end);
            } else {
                if let Some(stop) = fused.take() {
                    out.push((end, stop));
                }
                out.push((start, end));
            }
            end = start;
        }
        if let Some(stop) = fused {
            out.push((0, stop));
        }
        out.reverse();
        out.into_iter()
            .map(|(a, b)| {
                let id = self
                    .find(&bytes[a..b])
                    .map_or(self.unk_id, |entry| self.ids[entry]);
                (a, b, id)
            })
            .collect()
    }
}

impl Model for CompactUnigram {
    type Trainer = UnigramTrainer;

    fn tokenize(&self, sequence: &str) -> Result<Vec<Token>> {
        if sequence.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .encode(sequence)
            .into_iter()
            .map(|(a, b, id)| Token::new(id, sequence[a..b].to_owned(), (a, b)))
            .collect())
    }

    fn token_to_id(&self, token: &str) -> Option<u32> {
        self.find(token.as_bytes()).map(|entry| self.ids[entry])
    }

    fn id_to_token(&self, id: u32) -> Option<String> {
        let entry = *self.entry_of.get(id as usize)? as usize;
        Some(String::from_utf8_lossy(self.piece(entry)).into_owned())
    }

    fn get_vocab(&self) -> HashMap<String, u32> {
        (0..self.ids.len())
            .map(|e| {
                (
                    String::from_utf8_lossy(self.piece(e)).into_owned(),
                    self.ids[e],
                )
            })
            .collect()
    }

    fn get_vocab_size(&self) -> usize {
        self.scores.len()
    }

    fn save(&self, _: &Path, _: Option<&str>) -> Result<Vec<PathBuf>> {
        Err("saving is not supported".into())
    }

    fn get_trainer(&self) -> UnigramTrainer {
        UnigramTrainer::default()
    }
}

impl<'de> Deserialize<'de> for CompactUnigram {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = CompactUnigram;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a Unigram model")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut vocab: Option<Vec<(String, f64)>> = None;
                let mut unk_id: Option<usize> = None;
                let mut byte_fallback = false;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "type" => {
                            if map.next_value::<String>()? != "Unigram" {
                                return Err(de::Error::custom("not a Unigram model"));
                            }
                        }
                        "vocab" => vocab = Some(map.next_value()?),
                        "unk_id" => unk_id = map.next_value()?,
                        "byte_fallback" => byte_fallback = map.next_value()?,
                        _ => {
                            map.next_value::<de::IgnoredAny>()?;
                        }
                    }
                }
                if byte_fallback {
                    return Err(de::Error::custom("byte fallback is not supported"));
                }
                let vocab = vocab.ok_or_else(|| de::Error::missing_field("vocab"))?;
                let unk_id = unk_id.ok_or_else(|| de::Error::missing_field("unk_id"))?;
                CompactUnigram::new(vocab, unk_id).map_err(de::Error::custom)
            }
        }
        deserializer.deserialize_map(Fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> CompactUnigram {
        CompactUnigram::new(
            vec![
                ("<unk>".into(), 0.0),
                ("a".into(), -1.0),
                ("ab".into(), -1.5),
                ("b".into(), -1.0),
                ("abc".into(), -4.0),
                ("c".into(), -2.0),
                ("b".into(), -0.5),
            ],
            0,
        )
        .expect("model")
    }

    fn ids(m: &CompactUnigram, s: &str) -> Vec<u32> {
        m.tokenize(s)
            .expect("tokens")
            .iter()
            .map(|t| t.id)
            .collect()
    }

    #[test]
    fn picks_the_best_path() {
        let m = model();
        assert_eq!(ids(&m, "ab"), [2]);
        assert_eq!(ids(&m, "abc"), [2, 5]);
        assert_eq!(m.token_to_id("b"), Some(6));
        assert_eq!(m.id_to_token(3).as_deref(), Some("b"));
    }

    #[test]
    fn fuses_unknown_runs() {
        let m = model();
        let tokens = m.tokenize("xéa").expect("tokens");
        assert_eq!(tokens.iter().map(|t| t.id).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(tokens[0].offsets, (0, 3));
        assert_eq!(tokens[1].offsets, (3, 4));
    }
}
