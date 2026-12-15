use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use thelemail_embed::pool::normalized;
use thelemail_embed::{DIMENSIONS, decode_half};

use crate::compile::{
    Fragment, Grouping, QueryContext, Resolution, Sort, compile_root, render, universe_fragment,
};
use crate::engine::{Channel, Engine, MatchedPassage, PAGE_SIZE, PassageAt, Session, order_by};
use crate::functions::significant;
use crate::passages::{self, ScanEpoch};
use crate::query::{ParsedQuery, QueryError, meaning_split};
use crate::types::{coverage, dimension, kind};

pub const MEANING_GROUPS: usize = 1000;
pub const MATRIX_CAPACITY: usize = 400_000;
pub const RRF_K: f64 = 60.0;
const CANDIDATE_GROUPS: usize = 2000;
const CANDIDATE_PASSAGES: usize = 4;
const RESCORE_GROUPS: usize = 256;
const RESCORE_MARGIN: f64 = 0.02;
const PASSAGE_CHARS: usize = 400;
const COMPACT_ROWS: usize = 16_384;

pub fn decoded(bytes: &[u8]) -> Option<[f32; DIMENSIONS]> {
    let v: [f32; DIMENSIONS] = decode_half(bytes).try_into().ok()?;
    normalized(&v)
}

pub fn quantize(v: &[f32; DIMENSIONS], out: &mut [i8]) -> f64 {
    let mut max = 0f64;
    for x in v {
        max = max.max(f64::from(x.abs()));
    }
    if max == 0.0 {
        out.fill(0);
        return 0.0;
    }
    let k = 127.0 / max;
    for (o, x) in out.iter_mut().zip(v) {
        *o = (f64::from(*x) * k + 0.5).floor() as i8;
    }
    max / 127.0
}

fn dot(a: &[f32; DIMENSIONS], b: &[f32; DIMENSIONS]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum()
}

struct Entry {
    rows: Vec<usize>,
    date: i64,
}

pub struct Matrix {
    epoch: i64,
    seq: i64,
    capacity: usize,
    data: Vec<i8>,
    scale: Vec<f32>,
    source: Vec<i64>,
    ordinal: Vec<i64>,
    dead: Vec<bool>,
    live: usize,
    entries: HashMap<i64, Entry>,
    oldest: BinaryHeap<Reverse<(i64, i64)>>,
    omitted: HashSet<i64>,
}

impl Matrix {
    pub fn new(epoch: i64, capacity: usize) -> Self {
        Self {
            epoch,
            seq: 0,
            capacity,
            data: Vec::new(),
            scale: Vec::new(),
            source: Vec::new(),
            ordinal: Vec::new(),
            dead: Vec::new(),
            live: 0,
            entries: HashMap::new(),
            oldest: BinaryHeap::new(),
            omitted: HashSet::new(),
        }
    }

    pub fn size(&self) -> usize {
        self.source.len()
    }

    pub fn live(&self) -> usize {
        self.live
    }

    pub fn omitted(&self) -> &HashSet<i64> {
        &self.omitted
    }

    fn omit(&mut self, source: i64) {
        self.remove(source);
        self.omitted.insert(source);
    }

    fn oldest_live(&mut self) -> Option<(i64, i64)> {
        loop {
            let Reverse((date, source)) = *self.oldest.peek()?;
            if self.entries.get(&source).is_some_and(|e| e.date == date) {
                return Some((date, source));
            }
            self.oldest.pop();
        }
    }

    pub fn add(&mut self, source: i64, date: i64, vectors: &[(i64, [f32; DIMENSIONS])]) -> bool {
        self.remove(source);
        if vectors.is_empty() {
            self.entries.insert(
                source,
                Entry {
                    rows: Vec::new(),
                    date,
                },
            );
            return true;
        }
        if vectors.len() > self.capacity {
            self.omitted.insert(source);
            return false;
        }
        while self.live + vectors.len() > self.capacity {
            match self.oldest_live() {
                Some(oldest) if oldest < (date, source) => {
                    self.remove(oldest.1);
                    self.omitted.insert(oldest.1);
                }
                _ => {
                    self.omitted.insert(source);
                    return false;
                }
            }
        }
        let mut rows = Vec::with_capacity(vectors.len());
        for (ordinal, v) in vectors {
            let row = self.source.len();
            let at = self.data.len();
            self.data.resize(at + DIMENSIONS, 0);
            self.scale.push(quantize(v, &mut self.data[at..]) as f32);
            self.source.push(source);
            self.ordinal.push(*ordinal);
            self.dead.push(false);
            rows.push(row);
        }
        self.live += rows.len();
        self.entries.insert(source, Entry { rows, date });
        self.oldest.push(Reverse((date, source)));
        true
    }

    pub fn remove(&mut self, source: i64) {
        self.omitted.remove(&source);
        let Some(entry) = self.entries.remove(&source) else {
            return;
        };
        for row in &entry.rows {
            self.dead[*row] = true;
        }
        self.live -= entry.rows.len();
        if self.size() - self.live > COMPACT_ROWS.max(self.size() >> 2) {
            self.compact();
        }
    }

    fn compact(&mut self) {
        let mut moved = vec![usize::MAX; self.size()];
        let mut to = 0;
        for (row, slot) in moved.iter_mut().enumerate() {
            if self.dead[row] {
                continue;
            }
            if to != row {
                self.data
                    .copy_within(row * DIMENSIONS..(row + 1) * DIMENSIONS, to * DIMENSIONS);
                self.scale[to] = self.scale[row];
                self.source[to] = self.source[row];
                self.ordinal[to] = self.ordinal[row];
            }
            self.dead[to] = false;
            *slot = to;
            to += 1;
        }
        self.data.truncate(to * DIMENSIONS);
        self.scale.truncate(to);
        self.source.truncate(to);
        self.ordinal.truncate(to);
        self.dead.truncate(to);
        for entry in self.entries.values_mut() {
            for r in &mut entry.rows {
                *r = moved[*r];
            }
        }
    }

    fn scan(
        &self,
        query: &[i8],
        query_scale: f64,
        group_of: &HashMap<i64, i64>,
        mut sink: impl FnMut(usize, i64, f64),
    ) {
        for row in 0..self.size() {
            if self.dead[row] {
                continue;
            }
            let Some(&group) = group_of.get(&self.source[row]) else {
                continue;
            };
            let data = &self.data[row * DIMENSIONS..(row + 1) * DIMENSIONS];
            let acc: i32 = data
                .iter()
                .zip(query)
                .map(|(a, b)| i32::from(*a) * i32::from(*b))
                .sum();
            sink(
                row,
                group,
                f64::from(acc) * f64::from(self.scale[row]) * query_scale,
            );
        }
    }

    fn reload(&mut self, conn: &Connection, source: i64) -> rusqlite::Result<()> {
        let date: Option<i64> = conn
            .prepare_cached("SELECT date FROM search_sources WHERE id = ?")?
            .query_row([source], |r| r.get(0))
            .optional()?;
        let Some(date) = date else {
            self.remove(source);
            return Ok(());
        };
        let vectors: Vec<(i64, [f32; DIMENSIONS])> = conn
            .prepare_cached(
                "SELECT ordinal, vector FROM search_passages WHERE epoch = ? AND source = ? ORDER BY ordinal",
            )?
            .query_map(params![self.epoch, source], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?
            .filter_map(|r| r.ok().and_then(|(o, b)| decoded(&b).map(|v| (o, v))))
            .collect();
        if vectors.is_empty() {
            self.remove(source);
        } else {
            self.add(source, date, &vectors);
        }
        Ok(())
    }

    fn build(conn: &Connection, epoch: i64, capacity: usize) -> rusqlite::Result<Self> {
        let mut matrix = Self::new(epoch, capacity);
        matrix.seq = passages::log_head(conn)?;
        let mut stmt = conn.prepare(
            "SELECT s.id, s.date, p.ordinal, p.vector FROM search_sources s
             JOIN search_passages p ON p.epoch = ? AND p.source = s.id
             ORDER BY s.date DESC, s.kind, s.source_id, p.ordinal",
        )?;
        let mut rows = stmt.query([epoch])?;
        let mut source = -1i64;
        let mut date = 0i64;
        let mut vectors: Vec<(i64, [f32; DIMENSIONS])> = Vec::new();
        let flush =
            |m: &mut Matrix, source: i64, date: i64, v: &mut Vec<(i64, [f32; DIMENSIONS])>| {
                if source < 0 {
                    return;
                }
                if m.live >= m.capacity {
                    m.omit(source);
                } else {
                    m.add(source, date, v);
                }
                v.clear();
            };
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            if id != source {
                flush(&mut matrix, source, date, &mut vectors);
                source = id;
                date = row.get(1)?;
            }
            if matrix.live < matrix.capacity {
                let bytes: Vec<u8> = row.get(3)?;
                if let Some(v) = decoded(&bytes) {
                    vectors.push((row.get(2)?, v));
                }
            }
        }
        flush(&mut matrix, source, date, &mut vectors);
        Ok(matrix)
    }
}

pub fn ready(
    slot: &mut Option<Matrix>,
    conn: &Connection,
    epoch: i64,
    capacity: usize,
) -> rusqlite::Result<()> {
    if let Some(m) = slot.as_mut()
        && m.epoch == epoch
        && m.capacity == capacity
    {
        let head = passages::log_head(conn)?;
        if head == m.seq {
            return Ok(());
        }
        if head > m.seq
            && let Some((head, sources)) = passages::changed_since(conn, m.seq)?
            && !sources.contains(&0)
        {
            for source in sources {
                m.reload(conn, source)?;
            }
            m.seq = head;
            return Ok(());
        }
    }
    *slot = None;
    *slot = Some(Matrix::build(conn, epoch, capacity)?);
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct Scored {
    item: usize,
    score: f64,
}

struct HeldGroup {
    group: i64,
    score: f64,
    items: Vec<Scored>,
}

struct GroupHeap {
    capacity: usize,
    per_group: usize,
    group: Vec<i64>,
    score: Vec<f64>,
    slot: HashMap<i64, usize>,
    items: HashMap<i64, Vec<Scored>>,
}

impl GroupHeap {
    fn new(capacity: usize, per_group: usize) -> Self {
        Self {
            capacity,
            per_group,
            group: Vec::new(),
            score: Vec::new(),
            slot: HashMap::new(),
            items: HashMap::new(),
        }
    }

    fn worse(&self, a: usize, b: usize) -> bool {
        self.score[a] < self.score[b]
            || (self.score[a] == self.score[b] && self.group[a] > self.group[b])
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.group.swap(a, b);
        self.score.swap(a, b);
        self.slot.insert(self.group[a], a);
        self.slot.insert(self.group[b], b);
    }

    fn up(&mut self, mut i: usize) {
        while i > 0 {
            let parent = (i - 1) >> 1;
            if !self.worse(i, parent) {
                return;
            }
            self.swap(i, parent);
            i = parent;
        }
    }

    fn down(&mut self, mut i: usize) {
        let n = self.group.len();
        loop {
            let l = 2 * i + 1;
            let r = l + 1;
            let mut m = i;
            if l < n && self.worse(l, m) {
                m = l;
            }
            if r < n && self.worse(r, m) {
                m = r;
            }
            if m == i {
                return;
            }
            self.swap(i, m);
            i = m;
        }
    }

    fn keep(&mut self, group: i64, item: usize, score: f64) {
        let per = self.per_group;
        let list = self.items.entry(group).or_default();
        if list.len() >= per && list.last().is_some_and(|l| score <= l.score) {
            return;
        }
        let mut i = list.len();
        while i > 0 && list[i - 1].score < score {
            i -= 1;
        }
        list.insert(i, Scored { item, score });
        if list.len() > per {
            list.pop();
        }
    }

    fn offer(&mut self, group: i64, score: f64, item: usize) {
        if let Some(&slot) = self.slot.get(&group) {
            self.keep(group, item, score);
            if score > self.score[slot] {
                self.score[slot] = score;
                self.down(slot);
            }
            return;
        }
        if self.group.len() < self.capacity {
            self.group.push(group);
            self.score.push(score);
            self.slot.insert(group, self.group.len() - 1);
            self.keep(group, item, score);
            self.up(self.group.len() - 1);
            return;
        }
        let min = self.score[0];
        if score < min || (score == min && group > self.group[0]) {
            return;
        }
        let evicted = self.group[0];
        self.slot.remove(&evicted);
        self.items.remove(&evicted);
        self.group[0] = group;
        self.score[0] = score;
        self.slot.insert(group, 0);
        self.keep(group, item, score);
        self.down(0);
    }

    fn groups(mut self) -> Vec<HeldGroup> {
        let mut out: Vec<HeldGroup> = self
            .group
            .iter()
            .zip(&self.score)
            .map(|(g, s)| HeldGroup {
                group: *g,
                score: *s,
                items: self.items.remove(g).unwrap_or_default(),
            })
            .collect();
        out.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(Ordering::Equal)
                .then(a.group.cmp(&b.group))
        });
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub key: String,
    pub date: i64,
    pub tier: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fused {
    pub key: String,
    pub channel: Channel,
    pub tier: i64,
    pub score: f64,
    pub date: i64,
    pub lexical: Option<usize>,
    pub semantic: Option<usize>,
}

pub fn fuse(lexical: &[Ranked], semantic: &[Ranked], limit: usize) -> Vec<Fused> {
    let mut order: Vec<String> = Vec::new();
    let mut all: HashMap<String, Fused> = HashMap::new();
    for (side, list) in [(false, lexical), (true, semantic)] {
        for (i, item) in list.iter().enumerate() {
            let rank = i + 1;
            let entry = match all.get_mut(&item.key) {
                None => {
                    order.push(item.key.clone());
                    all.entry(item.key.clone()).or_insert(Fused {
                        key: item.key.clone(),
                        channel: if side {
                            Channel::Meaning
                        } else {
                            Channel::Words
                        },
                        tier: 0,
                        score: 0.0,
                        date: item.date,
                        lexical: None,
                        semantic: None,
                    })
                }
                Some(e) => {
                    let taken = if side { e.semantic } else { e.lexical };
                    if taken.is_some() {
                        continue;
                    }
                    e.channel = Channel::Both;
                    e
                }
            };
            if side {
                entry.semantic = Some(rank);
            } else {
                entry.lexical = Some(rank);
            }
            entry.tier = entry.tier.max(item.tier);
            entry.score += 1.0 / (RRF_K + rank as f64);
        }
    }
    let mut out: Vec<Fused> = order.into_iter().filter_map(|k| all.remove(&k)).collect();
    out.sort_by(compare_fused);
    out.truncate(limit);
    out
}

fn compare_fused(a: &Fused, b: &Fused) -> Ordering {
    b.tier
        .cmp(&a.tier)
        .then(b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal))
        .then(b.date.cmp(&a.date))
        .then(a.key.encode_utf16().cmp(b.key.encode_utf16()))
}

pub(crate) fn passage(
    conn: &Connection,
    at: PassageAt,
) -> rusqlite::Result<Option<MatchedPassage>> {
    let head: Option<(i64, Option<String>, Option<String>)> = conn
        .prepare_cached(
            "SELECT field, attachment_id, place FROM search_passages WHERE epoch = ? AND source = ? AND ordinal = ?",
        )?
        .query_row(params![at.epoch, at.source, at.ordinal], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((field, attachment_id, place)) = head else {
        return Ok(None);
    };
    let reference: Option<(String, i64, i64)> = conn
        .prepare_cached(
            "SELECT p.text, r.start, r.end FROM search_passage_refs r JOIN search_parts p ON p.id = r.part
             WHERE r.epoch = ? AND r.source = ? AND r.ordinal = ? ORDER BY r.part, r.start LIMIT 1",
        )?
        .query_row(params![at.epoch, at.source, at.ordinal], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let text = reference
        .map(|(text, start, end)| {
            let start = start.max(0) as usize;
            let end = (end.max(0) as usize).min(start + PASSAGE_CHARS);
            utf16_slice(&text, start, end)
        })
        .unwrap_or_default();
    Ok(Some(MatchedPassage {
        field,
        attachment_id,
        place,
        text,
    }))
}

fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = end.min(units.len());
    let start = start.min(end);
    String::from_utf16_lossy(&units[start..end])
}

#[derive(Clone, Copy, Debug)]
pub struct MeaningOptions<'a> {
    pub group: Grouping,
    pub exclude: Option<u64>,
    pub vector: &'a [f32; DIMENSIONS],
    pub epoch: ScanEpoch,
    pub capacity: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MeaningSummary {
    pub id: u64,
    pub groups: i64,
    pub pages: usize,
    pub eligible: i64,
    pub incomplete: i64,
    pub capped: i64,
    pub scanned: i64,
    pub rebuilding: bool,
    pub resolved: Vec<Resolution>,
}

#[derive(Debug)]
pub enum MeaningError {
    Words,
    Stale,
    Query(QueryError),
    Sql(rusqlite::Error),
}

impl From<rusqlite::Error> for MeaningError {
    fn from(err: rusqlite::Error) -> Self {
        MeaningError::Sql(err)
    }
}

#[derive(Clone, Copy)]
struct Rescored {
    group: i64,
    source: i64,
    ordinal: i64,
    score: f64,
}

struct Head {
    kind: i64,
    date: i64,
    sid: String,
    thread: Option<String>,
}

impl Engine {
    pub fn meaning(
        &mut self,
        conn: &Connection,
        query: &ParsedQuery,
        ctx: &QueryContext,
        options: MeaningOptions<'_>,
    ) -> Result<MeaningSummary, MeaningError> {
        let split = meaning_split(query.root.as_ref()).ok_or(MeaningError::Words)?;
        let excluded = match options.exclude {
            None => None,
            Some(id) => match self.sessions.get(&id) {
                Some(s) if s.done && !s.invalid && s.group == options.group => {
                    Some(s.prefix.clone())
                }
                _ => return Err(MeaningError::Stale),
            },
        };
        let plan =
            compile_root(split.rest.as_ref(), &query.universe, ctx).map_err(MeaningError::Query)?;
        let lexical = compile_root(Some(&split.lexical), &query.universe, ctx)
            .map_err(MeaningError::Query)?;
        self.next += 1;
        let id = self.next;
        self.sessions.insert(
            id,
            Session::new(
                id,
                Sort::Relevance,
                options.group,
                lexical.highlights.clone(),
            ),
        );
        match self.meaning_in(conn, id, &plan, &lexical, excluded.as_deref(), options) {
            Ok(summary) => {
                if let Some(s) = self.sessions.get_mut(&id) {
                    s.done = true;
                }
                Ok(summary)
            }
            Err(err) => {
                self.close(conn, id);
                Err(MeaningError::Sql(err))
            }
        }
    }

    fn meaning_in(
        &mut self,
        conn: &Connection,
        id: u64,
        plan: &crate::compile::Plan,
        lexical_plan: &crate::compile::Plan,
        excluded: Option<&str>,
        options: MeaningOptions<'_>,
    ) -> rusqlite::Result<MeaningSummary> {
        let mut leaf_tables = Vec::new();
        for (k, leaf) in plan.leaves.iter().enumerate() {
            let table = self.table(
                conn,
                id,
                &format!("l{k}"),
                "source INTEGER PRIMARY KEY, score REAL NOT NULL",
                &[],
            )?;
            for step in &leaf.steps {
                self.step(conn, step, &table, None)?;
            }
            leaf_tables.push(table);
        }
        let universe = universe_fragment(plan);
        let expr = render(&plan.expr, plan, &|leaf| leaf_tables[leaf].clone());
        let epoch = options.epoch.epoch;
        ready(&mut self.matrix, conn, epoch, options.capacity)?;
        let matrix = self.matrix.take().expect("matrix ready");
        let result = self.meaning_scan(
            conn,
            id,
            &matrix,
            &universe,
            &expr,
            plan,
            lexical_plan,
            excluded,
            options,
        );
        self.matrix = Some(matrix);
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn meaning_scan(
        &mut self,
        conn: &Connection,
        id: u64,
        matrix: &Matrix,
        universe: &Fragment,
        expr: &Fragment,
        plan: &crate::compile::Plan,
        lexical_plan: &crate::compile::Plan,
        excluded: Option<&str>,
        options: MeaningOptions<'_>,
    ) -> rusqlite::Result<MeaningSummary> {
        let epoch = options.epoch.epoch;
        let covered = if options.epoch.current {
            Fragment::new(
                "EXISTS (SELECT 1 FROM search_coverage c WHERE c.source = s.id AND c.dimension = ? AND c.state = ?)",
                vec![
                    Value::Integer(dimension::SEMANTIC),
                    Value::Integer(coverage::COMPLETE),
                ],
            )
        } else {
            Fragment::new(
                "EXISTS (SELECT 1 FROM search_passages p WHERE p.epoch = ? AND p.source = s.id)",
                vec![Value::Integer(epoch)],
            )
        };
        let by_thread = options.group == Grouping::Thread;
        let outside = match excluded {
            Some(prefix) => format!(
                " AND NOT EXISTS (SELECT 1 FROM {prefix}_g x WHERE x.grp = {})",
                crate::engine::group_key(options.group)
            ),
            None => String::new(),
        };
        let sql = format!(
            "SELECT s.id, CASE WHEN s.kind = {} THEN s.thread_id END, NOT {} FROM search_sources s
             WHERE {} AND {}{outside}",
            kind::MESSAGE,
            covered.sql,
            universe.sql,
            expr.sql
        );
        let mut values = covered.params.clone();
        values.extend(universe.params.iter().cloned());
        values.extend(expr.params.iter().cloned());
        let max_id: i64 =
            conn.query_row("SELECT coalesce(max(id), 0) FROM search_sources", [], |r| {
                r.get(0)
            })?;
        let size = max_id + 1;
        let mut group_of: HashMap<i64, i64> = HashMap::new();
        let mut thread_groups: HashMap<String, i64> = HashMap::new();
        let mut eligible = 0i64;
        let mut incomplete = 0i64;
        {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(values))?;
            while let Some(row) = rows.next()? {
                let source: i64 = row.get(0)?;
                let thread: Option<String> = row.get(1)?;
                let missing: i64 = row.get(2)?;
                incomplete += missing;
                let group = match thread.filter(|t| by_thread && !t.is_empty()) {
                    Some(t) => {
                        let next = size + thread_groups.len() as i64;
                        *thread_groups.entry(t).or_insert(next)
                    }
                    None => source,
                };
                group_of.insert(source, group);
                eligible += 1;
            }
        }
        let capped = matrix
            .omitted()
            .iter()
            .filter(|s| group_of.contains_key(s))
            .count() as i64;
        incomplete += capped;

        let mut query = vec![0i8; DIMENSIONS];
        let query_scale = quantize(options.vector, &mut query);
        let mut heap = GroupHeap::new(CANDIDATE_GROUPS, CANDIDATE_PASSAGES);
        matrix.scan(&query, query_scale, &group_of, |row, group, score| {
            heap.offer(group, score, row)
        });
        let held = heap.groups();

        let mut heads: HashMap<i64, Head> = HashMap::new();
        {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT kind, date, source_id, CASE WHEN kind = {} THEN thread_id END FROM search_sources WHERE id = ?",
                kind::MESSAGE
            ))?;
            for g in &held {
                for item in &g.items {
                    let source = matrix.source[item.item];
                    if heads.contains_key(&source) {
                        continue;
                    }
                    let head = stmt
                        .query_row([source], |r| {
                            Ok(Head {
                                kind: r.get(0)?,
                                date: r.get(1)?,
                                sid: r.get(2)?,
                                thread: r.get(3)?,
                            })
                        })
                        .optional()?;
                    if let Some(head) = head {
                        heads.insert(source, head);
                    }
                }
            }
        }
        let key_of = |group: i64, source: i64| -> String {
            let head = &heads[&source];
            match (&head.thread, group >= size) {
                (Some(thread), true) => format!("t{thread}"),
                _ => format!("{}:{}", head.kind, head.sid),
            }
        };

        let mut wanted: Vec<usize> = Vec::new();
        for g in held.iter().take(RESCORE_GROUPS) {
            for item in &g.items {
                if item.score >= g.score - RESCORE_MARGIN {
                    wanted.push(item.item);
                }
            }
        }
        wanted.sort_by_key(|r| (matrix.source[*r], matrix.ordinal[*r]));
        let mut exact: HashMap<usize, f64> = HashMap::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT vector FROM search_passages WHERE epoch = ? AND source = ? AND ordinal = ?",
            )?;
            for row in wanted {
                let bytes: Option<Vec<u8>> = stmt
                    .query_row(
                        params![epoch, matrix.source[row], matrix.ordinal[row]],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(v) = bytes.as_deref().and_then(decoded) {
                    exact.insert(row, significant(dot(&v, options.vector)));
                }
            }
        }

        let rank = |a: &Rescored, b: &Rescored| -> Ordering {
            let (x, y) = (&heads[&a.source], &heads[&b.source]);
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(Ordering::Equal)
                .then(y.date.cmp(&x.date))
                .then(x.kind.cmp(&y.kind))
                .then(x.sid.encode_utf16().cmp(y.sid.encode_utf16()))
        };
        let mut finals: Vec<Rescored> = Vec::new();
        let mut member_scores: HashMap<i64, f64> = HashMap::new();
        for (i, g) in held.iter().enumerate() {
            let mut best: Option<Rescored> = None;
            for item in &g.items {
                let source = matrix.source[item.item];
                if group_of.get(&source) != Some(&g.group) || !heads.contains_key(&source) {
                    continue;
                }
                let score = if i < RESCORE_GROUPS {
                    exact.get(&item.item).copied()
                } else {
                    Some(significant(item.score))
                };
                let Some(score) = score else {
                    continue;
                };
                let e = member_scores.entry(source).or_insert(f64::NEG_INFINITY);
                *e = e.max(score);
                let scored = Rescored {
                    group: g.group,
                    source,
                    ordinal: matrix.ordinal[item.item],
                    score,
                };
                if best.is_none_or(|b| rank(&scored, &b) == Ordering::Less) {
                    best = Some(scored);
                }
            }
            if let Some(best) = best {
                finals.push(best);
            }
        }
        finals.sort_by(rank);
        finals.truncate(MEANING_GROUPS);

        self.next += 1;
        let words_id = self.next;
        self.sessions.insert(
            words_id,
            Session::new(words_id, Sort::Relevance, options.group, Vec::new()),
        );
        let fused = self.meaning_fuse(
            conn,
            id,
            words_id,
            lexical_plan,
            plan.leaves.len(),
            excluded,
            options.group,
            epoch,
            &finals,
            &member_scores,
            &heads,
            &group_of,
            &key_of,
        );
        self.close(conn, words_id);
        let fused = fused?;
        Ok(MeaningSummary {
            id,
            groups: fused as i64,
            pages: fused.div_ceil(PAGE_SIZE),
            eligible,
            incomplete,
            capped,
            scanned: matrix.live() as i64,
            rebuilding: options.epoch.rebuilding,
            resolved: plan.resolved.clone(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn meaning_fuse(
        &mut self,
        conn: &Connection,
        id: u64,
        words_id: u64,
        lexical_plan: &crate::compile::Plan,
        first_word: usize,
        excluded: Option<&str>,
        group: Grouping,
        epoch: i64,
        finals: &[Rescored],
        member_scores: &HashMap<i64, f64>,
        heads: &HashMap<i64, Head>,
        group_of: &HashMap<i64, i64>,
        key_of: &dyn Fn(i64, i64) -> String,
    ) -> rusqlite::Result<usize> {
        self.execute(
            conn,
            words_id,
            lexical_plan,
            crate::engine::QueryOptions::new(Sort::Relevance, group),
        )?;
        let words_prefix = self.sessions[&words_id].prefix.clone();
        let order = order_by(Sort::Relevance);
        let word_tables: Vec<String> = (first_word..lexical_plan.leaves.len())
            .map(|k| format!("{words_prefix}_l{k}"))
            .collect();
        let need = if word_tables.len() <= 2 {
            1
        } else {
            word_tables.len().div_ceil(2)
        };
        let matched = if word_tables.is_empty() {
            "0".to_owned()
        } else {
            word_tables
                .iter()
                .map(|t| format!("EXISTS (SELECT 1 FROM {t} WHERE source = m.source)"))
                .collect::<Vec<_>>()
                .join(" + ")
        };
        let not_excluded = excluded
            .map(|p| format!("AND g.grp NOT IN (SELECT grp FROM {p}_g)"))
            .unwrap_or_default();
        let lexical: Vec<Ranked> = conn
            .prepare(&format!(
                "SELECT grp, date, tier FROM (
                   SELECT g.grp, g.date, g.tier, g.score, g.kind, g.sid,
                     (SELECT max({matched}) FROM {words_prefix}_m m WHERE m.grp = g.grp) AS words
                   FROM {words_prefix}_g g WHERE 1 {not_excluded}
                 ) WHERE words >= ? ORDER BY words DESC, {order} LIMIT ?"
            ))?
            .query_map(params![need as i64, MEANING_GROUPS as i64], |r| {
                Ok(Ranked {
                    key: r.get(0)?,
                    date: r.get(1)?,
                    tier: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let semantic: Vec<Ranked> = finals
            .iter()
            .map(|f| Ranked {
                key: key_of(f.group, f.source),
                date: heads[&f.source].date,
                tier: 0,
            })
            .collect();
        let result = fuse(&lexical, &semantic, MEANING_GROUPS);
        let best: HashMap<String, &Rescored> = finals
            .iter()
            .map(|f| (key_of(f.group, f.source), f))
            .collect();
        let matches = self.table(
            conn,
            id,
            "m",
            "source INTEGER PRIMARY KEY, grp TEXT NOT NULL, thread TEXT, tier INTEGER NOT NULL, score REAL NOT NULL, date INTEGER NOT NULL, kind INTEGER NOT NULL, sid TEXT NOT NULL",
            &[format!("grp, {order}")],
        )?;
        let groups = self.table(
            conn,
            id,
            "g",
            "grp TEXT PRIMARY KEY, thread TEXT, n INTEGER NOT NULL, tier INTEGER NOT NULL, score REAL NOT NULL, date INTEGER NOT NULL, kind INTEGER NOT NULL, sid TEXT NOT NULL",
            std::slice::from_ref(&order),
        )?;
        let kept: HashMap<&str, &Fused> = result.iter().map(|f| (f.key.as_str(), f)).collect();
        let mut passages_at = HashMap::new();
        let mut channels = HashMap::new();
        {
            let mut insert_member = conn.prepare(&format!(
                "INSERT OR IGNORE INTO {matches} (source, grp, thread, tier, score, date, kind, sid) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"
            ))?;
            let mut insert_group = conn.prepare(&format!(
                "INSERT INTO {groups} (grp, thread, n, tier, score, date, kind, sid) VALUES (?, ?, 0, ?, ?, ?, ?, ?)"
            ))?;
            let mut copy_group = conn.prepare(&format!(
                "INSERT INTO {groups} (grp, thread, n, tier, score, date, kind, sid)
                 SELECT grp, thread, 0, ?, ?, date, kind, sid FROM {words_prefix}_g WHERE grp = ?"
            ))?;
            let mut copy_members = conn.prepare(&format!(
                "INSERT OR IGNORE INTO {matches} (source, grp, thread, tier, score, date, kind, sid)
                 SELECT source, grp, thread, tier, score, date, kind, sid FROM {words_prefix}_m WHERE grp = ?"
            ))?;
            let mut members: Vec<(&i64, &f64)> = member_scores.iter().collect();
            members.sort_by_key(|(s, _)| **s);
            for (source, score) in members {
                let key = key_of(group_of[source], *source);
                let Some(f) = kept.get(key.as_str()) else {
                    continue;
                };
                if f.semantic.is_none() {
                    continue;
                }
                let head = &heads[source];
                insert_member.execute(params![
                    source,
                    key,
                    head.thread,
                    f.tier,
                    score,
                    head.date,
                    head.kind,
                    head.sid
                ])?;
            }
            for f in &result {
                channels.insert(f.key.clone(), f.channel);
                if f.lexical.is_some() {
                    copy_members.execute([&f.key])?;
                }
                match (f.semantic, best.get(&f.key)) {
                    (Some(_), Some(top)) => {
                        let head = &heads[&top.source];
                        insert_group.execute(params![
                            f.key,
                            head.thread,
                            f.tier,
                            f.score,
                            head.date,
                            head.kind,
                            head.sid
                        ])?;
                        passages_at.insert(
                            f.key.clone(),
                            PassageAt {
                                epoch,
                                source: top.source,
                                ordinal: top.ordinal,
                            },
                        );
                    }
                    _ => {
                        copy_group.execute(params![f.tier, f.score, f.key])?;
                    }
                }
            }
        }
        conn.execute_batch(&format!(
            "UPDATE {groups} SET n = (SELECT count(*) FROM {matches} m WHERE m.grp = {groups}.grp)"
        ))?;
        if let Some(s) = self.sessions.get_mut(&id) {
            s.passages = passages_at;
            s.channels = channels;
        }
        Ok(result.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(key: &str, date: i64, tier: i64) -> Ranked {
        Ranked {
            key: key.to_owned(),
            date,
            tier,
        }
    }

    #[test]
    fn reciprocal_rank_fusion_labels_each_channel() {
        let out = fuse(
            &[r("a", 3, 1), r("b", 2, 0)],
            &[r("b", 2, 0), r("c", 1, 0)],
            10,
        );
        let keys: Vec<(&str, Channel)> = out.iter().map(|f| (f.key.as_str(), f.channel)).collect();
        assert_eq!(
            keys,
            [
                ("a", Channel::Words),
                ("b", Channel::Both),
                ("c", Channel::Meaning)
            ]
        );
        let b = &out[1];
        assert!((b.score - (1.0 / 62.0 + 1.0 / 61.0)).abs() < 1e-12);
    }

    #[test]
    fn the_heap_keeps_the_best_groups_and_their_best_items() {
        let mut heap = GroupHeap::new(2, 2);
        for (group, score, item) in [
            (1, 0.1, 0),
            (2, 0.5, 1),
            (3, 0.3, 2),
            (2, 0.9, 3),
            (2, 0.2, 4),
        ] {
            heap.offer(group, score, item);
        }
        let held = heap.groups();
        assert_eq!(held.iter().map(|g| g.group).collect::<Vec<_>>(), [2, 3]);
        assert_eq!(
            held[0].items.iter().map(|i| i.item).collect::<Vec<_>>(),
            [3, 1]
        );
    }

    #[test]
    fn the_matrix_drops_the_oldest_source_once_full() {
        let mut v = [0f32; DIMENSIONS];
        v[0] = 1.0;
        let mut m = Matrix::new(1, 2);
        assert!(m.add(10, 100, &[(0, v)]));
        assert!(m.add(11, 200, &[(0, v)]));
        assert!(m.add(12, 300, &[(0, v)]));
        assert!(m.omitted().contains(&10));
        assert!(!m.add(9, 50, &[(0, v)]));
        assert!(m.omitted().contains(&9));
        assert_eq!(m.live(), 2);
    }

    #[test]
    fn quantization_rounds_half_up_like_the_web() {
        let mut v = [0f32; DIMENSIONS];
        v[0] = 1.0;
        v[1] = -0.5 / 127.0 * 1.0;
        let mut out = vec![0i8; DIMENSIONS];
        let scale = quantize(&v, &mut out);
        assert_eq!(out[0], 127);
        assert_eq!(out[1], 0);
        assert!((scale - 1.0 / 127.0).abs() < 1e-12);
    }
}
