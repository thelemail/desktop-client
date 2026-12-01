use std::collections::HashMap;

use thelemail_core::Core;
use thelemail_core::api::collections::CollectionKind;
use thelemail_core::collections::tree::CollectionEntry;
use thelemail_core::mailbox::present::LabelEntry;

#[derive(Debug, Clone, Default)]
pub struct Names {
    pub labels: Vec<CollectionEntry>,
    pub folders: Vec<CollectionEntry>,
    label_index: HashMap<String, usize>,
    folder_index: HashMap<String, usize>,
}

impl Names {
    pub fn of(core: &Core, account_id: &str) -> Self {
        let collections = core.collections();
        let labels = collections
            .entries(account_id, CollectionKind::Label)
            .unwrap_or_default();
        let folders = collections
            .entries(account_id, CollectionKind::Folder)
            .unwrap_or_default();
        Self {
            label_index: index(&labels),
            folder_index: index(&folders),
            labels,
            folders,
        }
    }

    pub fn label(&self, id: &str) -> Option<LabelEntry> {
        let entry = &self.labels[*self.label_index.get(id)?];
        (!entry.node.sealed).then(|| LabelEntry {
            id: entry.node.id.clone(),
            name: entry.node.name.clone(),
            path: entry.path.clone(),
            color: entry.node.color.clone(),
        })
    }

    pub fn folder(&self, id: &str) -> Option<String> {
        let entry = &self.folders[*self.folder_index.get(id)?];
        (!entry.node.sealed).then(|| entry.path.clone())
    }
}

fn index(entries: &[CollectionEntry]) -> HashMap<String, usize> {
    entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.node.id.clone(), i))
        .collect()
}
