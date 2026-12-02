pub const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_ATTACHMENTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitError {
    TooMany,
    TooLarge { name: String },
    TotalTooLarge,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Admitted {
    pub accepted: Vec<usize>,
    pub error: Option<AdmitError>,
}

pub fn admit(existing: &[u64], incoming: &[(String, u64)]) -> Admitted {
    let mut count = existing.len();
    let mut total: u64 = existing.iter().sum();
    let mut out = Admitted::default();
    for (i, (name, size)) in incoming.iter().enumerate() {
        if count >= MAX_ATTACHMENTS {
            out.error = Some(AdmitError::TooMany);
            return out;
        }
        if *size > MAX_ATTACHMENT_BYTES {
            out.error = Some(AdmitError::TooLarge { name: name.clone() });
            continue;
        }
        if total + size > MAX_TOTAL_BYTES {
            out.error = Some(AdmitError::TotalTooLarge);
            continue;
        }
        count += 1;
        total += size;
        out.accepted.push(i);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn files(sizes: &[u64]) -> Vec<(String, u64)> {
        sizes
            .iter()
            .enumerate()
            .map(|(i, s)| (format!("f{i}"), *s))
            .collect()
    }

    #[test]
    fn oversized_files_are_skipped_and_the_rest_still_admitted() {
        let got = admit(&[], &files(&[MB, 26 * MB, 2 * MB]));
        assert_eq!(got.accepted, [0, 2]);
        assert_eq!(got.error, Some(AdmitError::TooLarge { name: "f1".into() }));
    }

    #[test]
    fn the_total_cap_skips_what_no_longer_fits() {
        let got = admit(&[24 * MB, 24 * MB], &files(&[3 * MB, MB]));
        assert_eq!(got.accepted, [1]);
        assert_eq!(got.error, Some(AdmitError::TotalTooLarge));
    }

    #[test]
    fn the_count_cap_stops_at_twenty() {
        let got = admit(&[1; 19], &files(&[1, 1, 1]));
        assert_eq!(got.accepted, [0]);
        assert_eq!(got.error, Some(AdmitError::TooMany));
    }
}
