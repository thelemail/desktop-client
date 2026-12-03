pub const MAX_SUGGESTIONS: usize = 8;

pub fn allowed_edits(length: usize) -> usize {
    match length {
        4..=7 => 1,
        8..=32 => 2,
        _ => 0,
    }
}
