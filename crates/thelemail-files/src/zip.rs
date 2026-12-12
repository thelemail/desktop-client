use std::collections::HashMap;
use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::{Sink, State, Step, Stop};

const RATIO_FLOOR: u64 = 64 * 1024;
const MALFORMED: Stop = Stop(State::Malformed);

pub(crate) fn is_zip(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && bytes[0] == 0x50
        && bytes[1] == 0x4b
        && (bytes[2] == 0x03 || bytes[2] == 0x05)
        && (bytes[3] == 0x04 || bytes[3] == 0x06)
}

fn normalized(name: &str) -> Option<String> {
    let drive =
        name.len() >= 2 && name.as_bytes()[0].is_ascii_alphabetic() && name.as_bytes()[1] == b':';
    if name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || drive
        || name.contains('\0')
    {
        return None;
    }
    let segments: Vec<&str> = name.split('/').collect();
    let last = segments.len() - 1;
    if segments
        .iter()
        .enumerate()
        .any(|(i, s)| *s == ".." || *s == "." || (s.is_empty() && i < last))
    {
        return None;
    }
    Some(name.to_lowercase())
}

pub(crate) struct Package<'b> {
    archive: ZipArchive<Cursor<&'b [u8]>>,
    entries: HashMap<String, usize>,
    expanded: u64,
}

impl<'b> Package<'b> {
    pub fn open(bytes: &'b [u8], sink: &Sink) -> Step<Self> {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|_| MALFORMED)?;
        let mut entries = HashMap::new();
        for index in 0..archive.len() {
            if index + 1 > sink.limits.max_entries {
                return Err(Stop(State::Partial));
            }
            let entry = archive.by_index_raw(index).map_err(|_| MALFORMED)?;
            let name = entry.name().map_err(|_| MALFORMED)?;
            let key = normalized(&name).ok_or(MALFORMED)?;
            if entry.is_dir() {
                continue;
            }
            if entries.insert(key, index).is_some() {
                return Err(MALFORMED);
            }
        }
        Ok(Self {
            archive,
            entries,
            expanded: 0,
        })
    }

    pub fn has(&self, path: &str) -> bool {
        self.entries.contains_key(&path.to_lowercase())
    }

    pub fn read(&mut self, path: &str, sink: &Sink) -> Step<Option<Vec<u8>>> {
        let Some(&index) = self.entries.get(&path.to_lowercase()) else {
            return Ok(None);
        };
        let (encrypted, compressed, size) = {
            let entry = self.archive.by_index_raw(index).map_err(|_| MALFORMED)?;
            (entry.encrypted(), entry.compressed_size(), entry.size())
        };
        if encrypted {
            return Err(Stop(State::PasswordRequired));
        }
        let remaining = (sink.limits.max_expanded as u64).saturating_sub(self.expanded);
        let ratio_cap = (compressed.saturating_mul(sink.limits.max_ratio as u64)).max(RATIO_FLOOR);
        if size > remaining || size > ratio_cap {
            return Err(Stop(State::Partial));
        }
        let limit = remaining.min(ratio_cap);
        let entry = self.archive.by_index(index).map_err(|_| MALFORMED)?;
        let mut out = Vec::new();
        let read = entry
            .take(limit + 1)
            .read_to_end(&mut out)
            .map_err(|_| MALFORMED)?;
        if read as u64 > limit {
            return Err(Stop(State::Partial));
        }
        self.expanded += read as u64;
        Ok(Some(out))
    }
}
