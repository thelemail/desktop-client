#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Pdf,
    Doc,
    Sheet,
    Slides,
    Zip,
    Video,
    Audio,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Image,
    Pdf,
    Text,
}

impl PreviewKind {
    pub fn max_bytes(self) -> u64 {
        match self {
            PreviewKind::Image | PreviewKind::Pdf => 25 * 1024 * 1024,
            PreviewKind::Text => 2 * 1024 * 1024,
        }
    }
}

const FILE_IMAGE_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "heic", "avif", "tif", "tiff",
];
const DOC_EXT: &[&str] = &["doc", "docx", "rtf", "txt", "md", "pages"];
const SHEET_EXT: &[&str] = &["xls", "xlsx", "csv", "numbers"];
const SLIDES_EXT: &[&str] = &["ppt", "pptx", "key"];
const ZIP_EXT: &[&str] = &["zip", "rar", "7z", "tar", "gz"];
const VIDEO_EXT: &[&str] = &["mp4", "mov", "webm", "avi", "mkv"];
const AUDIO_EXT: &[&str] = &["mp3", "wav", "aac", "flac", "m4a", "ogg"];

const IMAGE_TYPES: &[(&str, &str)] = &[
    ("image/png", "png"),
    ("image/jpeg", "jpg"),
    ("image/pjpeg", "jpg"),
    ("image/gif", "gif"),
    ("image/webp", "webp"),
    ("image/avif", "avif"),
    ("image/bmp", "bmp"),
    ("image/x-ms-bmp", "bmp"),
    ("image/svg+xml", "svg"),
    ("image/x-icon", "ico"),
    ("image/vnd.microsoft.icon", "ico"),
];
const IMAGE_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "gif", "webp", "avif", "bmp", "svg", "ico",
];
const TEXT_TYPES: &[&str] = &[
    "application/json",
    "application/ld+json",
    "application/xml",
    "application/x-yaml",
    "application/yaml",
    "application/toml",
    "application/x-sh",
    "application/sql",
    "application/javascript",
    "application/x-subrip",
    "application/pgp-keys",
    "application/pgp-signature",
];
const TEXT_EXT: &[&str] = &[
    "txt", "text", "log", "md", "markdown", "csv", "tsv", "json", "xml", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "env", "sql", "sh", "js", "ts", "css", "py", "go", "rs", "java", "c",
    "h", "cpp", "rb", "php", "swift", "kt", "srt", "vtt", "ics", "vcf", "asc", "diff", "patch",
];

pub fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn file_kind(name: &str) -> FileKind {
    let ext = extension(name);
    let ext = ext.as_str();
    if FILE_IMAGE_EXT.contains(&ext) {
        FileKind::Image
    } else if ext == "pdf" {
        FileKind::Pdf
    } else if DOC_EXT.contains(&ext) {
        FileKind::Doc
    } else if SHEET_EXT.contains(&ext) {
        FileKind::Sheet
    } else if SLIDES_EXT.contains(&ext) {
        FileKind::Slides
    } else if ZIP_EXT.contains(&ext) {
        FileKind::Zip
    } else if VIDEO_EXT.contains(&ext) {
        FileKind::Video
    } else if AUDIO_EXT.contains(&ext) {
        FileKind::Audio
    } else {
        FileKind::File
    }
}

fn base_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_lowercase()
}

fn by_extension(ext: &str) -> Option<PreviewKind> {
    if IMAGE_EXT.contains(&ext) {
        Some(PreviewKind::Image)
    } else if ext == "pdf" {
        Some(PreviewKind::Pdf)
    } else if TEXT_EXT.contains(&ext) {
        Some(PreviewKind::Text)
    } else {
        None
    }
}

pub fn preview_kind(content_type: &str, name: &str) -> Option<PreviewKind> {
    let base = base_type(content_type);
    let ext = extension(name);
    let opaque =
        base.is_empty() || base == "application/octet-stream" || base == "binary/octet-stream";
    if opaque {
        return by_extension(&ext);
    }
    if IMAGE_TYPES.iter().any(|(t, _)| *t == base) {
        return Some(PreviewKind::Image);
    }
    if base.starts_with("image/") {
        return None;
    }
    if base == "application/pdf" || base == "application/x-pdf" {
        return Some(PreviewKind::Pdf);
    }
    if base == "text/html" {
        return None;
    }
    if base.starts_with("text/")
        || TEXT_TYPES.contains(&base.as_str())
        || base.ends_with("+json")
        || base.ends_with("+xml")
    {
        return Some(PreviewKind::Text);
    }
    by_extension(&ext).filter(|kind| *kind != PreviewKind::Text)
}

pub fn can_preview(content_type: &str, name: &str, size: u64) -> bool {
    preview_kind(content_type, name).is_some_and(|kind| size <= kind.max_bytes())
}

pub fn image_format(content_type: &str, name: &str) -> String {
    let base = base_type(content_type);
    if let Some((_, ext)) = IMAGE_TYPES.iter().find(|(t, _)| *t == base) {
        return (*ext).to_owned();
    }
    match extension(name).as_str() {
        "jpeg" | "jfif" => "jpg".to_owned(),
        ext => ext.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_follow_the_last_dot_and_ignore_dotfiles() {
        assert_eq!(extension("Report.Final.PDF"), "pdf");
        assert_eq!(extension(".env"), "");
        assert_eq!(extension("README"), "");
    }

    #[test]
    fn file_kinds_match_the_web_table() {
        let cases = [
            ("a.HEIC", FileKind::Image),
            ("a.pdf", FileKind::Pdf),
            ("a.txt", FileKind::Doc),
            ("a.numbers", FileKind::Sheet),
            ("a.key", FileKind::Slides),
            ("a.tar", FileKind::Zip),
            ("a.mkv", FileKind::Video),
            ("a.m4a", FileKind::Audio),
            ("a.exe", FileKind::File),
            ("noext", FileKind::File),
        ];
        for (name, kind) in cases {
            assert_eq!(file_kind(name), kind, "{name}");
        }
    }

    #[test]
    fn preview_kinds_match_the_web_rules() {
        let cases = [
            ("image/png", "x", Some(PreviewKind::Image)),
            ("IMAGE/JPEG; charset=x", "x", Some(PreviewKind::Image)),
            ("image/heic", "a.png", None),
            ("image/tiff", "a.tiff", None),
            ("application/pdf", "x", Some(PreviewKind::Pdf)),
            ("application/x-pdf", "x", Some(PreviewKind::Pdf)),
            ("text/html", "a.txt", None),
            ("text/plain", "x", Some(PreviewKind::Text)),
            ("application/json", "x", Some(PreviewKind::Text)),
            ("application/vnd.api+json", "x", Some(PreviewKind::Text)),
            ("application/atom+xml", "x", Some(PreviewKind::Text)),
            ("application/x-unknown", "a.txt", None),
            ("application/x-unknown", "a.png", Some(PreviewKind::Image)),
            ("application/x-unknown", "a.pdf", Some(PreviewKind::Pdf)),
            ("", "a.jfif", Some(PreviewKind::Image)),
            ("application/octet-stream", "a.rs", Some(PreviewKind::Text)),
            ("binary/octet-stream", "a.pdf", Some(PreviewKind::Pdf)),
            ("application/octet-stream", "a.exe", None),
            ("application/zip", "a.zip", None),
        ];
        for (ct, name, kind) in cases {
            assert_eq!(preview_kind(ct, name), kind, "{ct} {name}");
        }
    }

    #[test]
    fn previews_stop_at_the_size_limits() {
        assert!(can_preview("image/png", "a.png", 25 * 1024 * 1024));
        assert!(!can_preview("image/png", "a.png", 25 * 1024 * 1024 + 1));
        assert!(can_preview("text/plain", "a.txt", 2 * 1024 * 1024));
        assert!(!can_preview("text/plain", "a.txt", 2 * 1024 * 1024 + 1));
        assert!(!can_preview("application/zip", "a.zip", 1));
    }

    #[test]
    fn image_formats_prefer_the_declared_type() {
        assert_eq!(image_format("image/pjpeg", "a.png"), "jpg");
        assert_eq!(image_format("", "a.JFIF"), "jpg");
        assert_eq!(image_format("application/octet-stream", "a.svg"), "svg");
    }
}
