#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyThreadIds {
    pub seed_id: String,
    pub external_message_id: Option<String>,
    pub references: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplyThreadHeaders {
    pub in_reply_to_message_id: String,
    pub in_reply_to_header: Option<String>,
    pub references: Vec<String>,
}

pub fn merge_references(existing: &[String], parent: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in existing {
        if !r.is_empty() && !out.contains(r) {
            out.push(r.clone());
        }
    }
    if let Some(parent) = parent.filter(|p| !p.is_empty())
        && !out.iter().any(|r| r == parent)
    {
        out.push(parent.to_owned());
    }
    out
}

pub fn reply_thread_headers(ids: &ReplyThreadIds) -> ReplyThreadHeaders {
    ReplyThreadHeaders {
        in_reply_to_message_id: ids.seed_id.clone(),
        in_reply_to_header: ids.external_message_id.clone(),
        references: merge_references(&ids.references, ids.external_message_id.as_deref()),
    }
}
