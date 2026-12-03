use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use fancy_regex::Regex;
use rusqlite::Connection;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;

use crate::text::fold_text;

const BOUNDED_CACHE: usize = 64;

#[derive(Default)]
struct Patterns {
    compiled: HashMap<String, Regex>,
    order: Vec<String>,
}

static BOUNDED: LazyLock<Mutex<Patterns>> = LazyLock::new(Mutex::default);

fn bounded_pattern(needle: &str) -> Option<Regex> {
    let mut cache = BOUNDED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(re) = cache.compiled.get(needle) {
        return Some(re.clone());
    }
    let word = r"[\p{L}\p{N}\p{M}]";
    let joiner = r"[-/_.#:@+]";
    let pattern = format!(
        "(?<!{word})(?<!{word}{joiner}){}(?!{word})(?!{joiner}{word})",
        fancy_regex::escape(needle)
    );
    let re = Regex::new(&pattern).ok()?;
    if cache.order.len() >= BOUNDED_CACHE {
        let oldest = cache.order.remove(0);
        cache.compiled.remove(&oldest);
    }
    cache.order.push(needle.to_owned());
    cache.compiled.insert(needle.to_owned(), re.clone());
    Some(re)
}

pub fn bounded(text: Option<&str>, needle: &str) -> bool {
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        return false;
    };
    if needle.is_empty() {
        return false;
    }
    let folded = fold_text(text);
    folded.contains(needle)
        && bounded_pattern(needle).is_some_and(|re| re.is_match(&folded).unwrap_or(false))
}

pub fn significant(value: f64) -> f64 {
    if value == 0.0 || !value.is_finite() {
        return if value == 0.0 { 0.0 } else { value };
    }
    format!("{value:.11e}").parse().unwrap_or(value)
}

pub fn extension(filename: &str) -> String {
    let folded = fold_text(filename);
    match folded.rfind('.') {
        Some(dot) if dot > 0 && dot < folded.len() - 1 => folded[dot + 1..].to_owned(),
        _ => String::new(),
    }
}

pub fn compare_code_points(a: &str, b: &str) -> Ordering {
    a.cmp(b)
}

pub fn edit_distance(a: &[char], b: &[char], max: usize) -> usize {
    if a.len().abs_diff(b.len()) > max {
        return max + 1;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        let mut best = i;
        for j in 1..=b.len() {
            let value = (prev[j] + 1)
                .min(row[j - 1] + 1)
                .min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            row.push(value);
            best = best.min(value);
        }
        if best > max {
            return max + 1;
        }
        prev = row;
    }
    prev[b.len()]
}

pub fn near_within(tokens: &[String], left: &[String], right: &[String], distance: usize) -> bool {
    let starts = |phrase: &[String]| -> Vec<usize> {
        if phrase.len() > tokens.len() {
            return Vec::new();
        }
        (0..=tokens.len() - phrase.len())
            .filter(|&i| phrase.iter().enumerate().all(|(j, t)| &tokens[i + j] == t))
            .collect()
    };
    let a = starts(left);
    let b = starts(right);
    for &x in &a {
        for &y in &b {
            let (end, second) = if x <= y {
                (x + left.len(), y)
            } else {
                (y + right.len(), x)
            };
            if end > second {
                continue;
            }
            if second - end <= distance {
                return true;
            }
        }
    }
    false
}

fn text_arg(value: ValueRef<'_>) -> Option<&str> {
    match value {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
        _ => None,
    }
}

pub fn register(conn: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8
        | FunctionFlags::SQLITE_DETERMINISTIC
        | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("tl_bounded", 2, flags, |ctx| {
        let value = text_arg(ctx.get_raw(0));
        let needle = text_arg(ctx.get_raw(1)).unwrap_or("");
        Ok(i64::from(bounded(value, needle)))
    })?;
    conn.create_scalar_function("tl_fold", 1, flags, |ctx| {
        Ok(text_arg(ctx.get_raw(0)).map(fold_text))
    })?;
    conn.create_scalar_function("tl_ext", 1, flags, |ctx| {
        Ok(text_arg(ctx.get_raw(0)).map(extension))
    })?;
    conn.create_scalar_function("tl_sig", 1, flags, |ctx| {
        let value = match ctx.get_raw(0) {
            ValueRef::Integer(i) => i as f64,
            ValueRef::Real(r) => r,
            _ => 0.0,
        };
        Ok(significant(value))
    })?;
    Ok(())
}
