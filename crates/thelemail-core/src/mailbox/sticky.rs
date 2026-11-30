use super::row::MailRow;

#[derive(Debug, Clone, PartialEq)]
pub struct StickyRow {
    pub id: String,
    pub index: usize,
    pub row: MailRow,
}

pub fn track_open_row(
    rows: &[MailRow],
    open_id: Option<&str>,
    prev: Option<&StickyRow>,
) -> Option<StickyRow> {
    let open_id = open_id?;
    if let Some(index) = rows.iter().position(|r| r.id == open_id) {
        return Some(StickyRow {
            id: open_id.to_owned(),
            index,
            row: rows[index].clone(),
        });
    }
    prev.filter(|p| p.id == open_id).cloned()
}

pub fn with_open_row(
    rows: &[MailRow],
    sticky: Option<&StickyRow>,
    open_id: Option<&str>,
    latest: impl Fn(&str) -> Option<MailRow>,
) -> Vec<MailRow> {
    let mut out = rows.to_vec();
    let Some(sticky) = sticky else {
        return out;
    };
    if Some(sticky.id.as_str()) != open_id || rows.iter().any(|r| r.id == sticky.id) {
        return out;
    }
    let row = latest(&sticky.id).unwrap_or_else(|| sticky.row.clone());
    out.insert(sticky.index.min(out.len()), row);
    out
}
