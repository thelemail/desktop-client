use std::io::Read;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stat {
    pub picked: Vec<Picked>,
    pub unreadable: Vec<String>,
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub fn stat(paths: &[PathBuf]) -> Stat {
    let mut out = Stat::default();
    for path in paths {
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => out.picked.push(Picked {
                path: path.clone(),
                name: display_name(path),
                size: meta.len(),
            }),
            _ => out.unreadable.push(display_name(path)),
        }
    }
    out
}

pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_ATTACHMENT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err(std::io::Error::other("grew past the attachment limit"));
    }
    Ok(bytes)
}

pub fn content_type_for(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "heic" => "image/heic",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/vnd.microsoft.icon",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "htm" | "html" => "text/html",
        "css" => "text/css",
        "xml" => "text/xml",
        "ics" => "text/calendar",
        "vcf" => "text/vcard",
        "json" => "application/json",
        "rtf" => "application/rtf",
        "eml" => "message/rfc822",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/x-m4a",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastedImage {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
    pub extension: &'static str,
}

pub fn pasted_image(content_type: &str, bytes: Vec<u8>) -> Option<PastedImage> {
    let kept = |content_type, extension| {
        Some(PastedImage {
            bytes: bytes.clone(),
            content_type,
            extension,
        })
    };
    let reencode = match content_type {
        "image/png" => return kept("image/png", "png"),
        "image/jpeg" => return kept("image/jpeg", "jpg"),
        "image/gif" => return kept("image/gif", "gif"),
        "image/webp" => return kept("image/webp", "webp"),
        "image/bmp" => image::ImageFormat::Bmp,
        "image/tiff" => image::ImageFormat::Tiff,
        _ => return None,
    };
    let decoded = image::load_from_memory_with_format(&bytes, reencode).ok()?;
    let mut png = std::io::Cursor::new(Vec::new());
    decoded.write_to(&mut png, image::ImageFormat::Png).ok()?;
    Some(PastedImage {
        bytes: png.into_inner(),
        content_type: "image/png",
        extension: "png",
    })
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

    #[test]
    fn content_types_follow_the_extension_case_blind() {
        assert_eq!(content_type_for("Report.PDF"), "application/pdf");
        assert_eq!(content_type_for("photo.jpeg"), "image/jpeg");
        assert_eq!(content_type_for("archive.tar.gz"), "application/gzip");
        assert_eq!(content_type_for("Keynote.key"), "application/octet-stream");
        assert_eq!(content_type_for("README"), "application/octet-stream");
    }

    #[test]
    fn folders_and_missing_paths_are_reported_by_name() {
        let dir = std::env::temp_dir().join(format!("att-stat-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("notes.txt");
        std::fs::write(&file, b"hello").unwrap();
        let got = stat(&[file.clone(), dir.clone(), dir.join("gone.txt")]);
        assert_eq!(
            got.picked,
            [Picked {
                path: file.clone(),
                name: "notes.txt".into(),
                size: 5
            }]
        );
        let folder = dir.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(got.unreadable, [folder, "gone.txt".to_owned()]);
        assert_eq!(read(&file).unwrap(), b"hello");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pasted_raster_images_keep_their_bytes_and_others_become_png() {
        let jpeg = pasted_image("image/jpeg", vec![1, 2, 3]).unwrap();
        assert_eq!(
            (jpeg.bytes, jpeg.content_type, jpeg.extension),
            (vec![1, 2, 3], "image/jpeg", "jpg")
        );

        let mut tiff = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3, 2)
            .write_to(&mut tiff, image::ImageFormat::Tiff)
            .unwrap();
        let png = pasted_image("image/tiff", tiff.into_inner()).unwrap();
        assert_eq!((png.content_type, png.extension), ("image/png", "png"));
        let back =
            image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((back.width(), back.height()), (3, 2));

        assert_eq!(pasted_image("image/tiff", vec![0; 8]), None);
        assert_eq!(pasted_image("image/svg+xml", b"<svg/>".to_vec()), None);
    }
}
