use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{ClipboardEntry, ClipboardItem, Image, ImageFormat};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pasted {
    Files(Vec<PathBuf>),
    Image(Arc<Image>),
}

fn inline_format(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Jpeg
            | ImageFormat::Webp
            | ImageFormat::Gif
            | ImageFormat::Bmp
            | ImageFormat::Tiff
    )
}

pub fn pasted(item: &ClipboardItem) -> Option<Pasted> {
    let entries = item.entries();
    if let Some(paths) = entries.iter().find_map(|e| match e {
        ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => Some(paths),
        _ => None,
    }) {
        return Some(Pasted::Files(paths.paths().to_vec()));
    }
    match entries {
        [ClipboardEntry::Image(image)]
            if inline_format(image.format) && !image.bytes.is_empty() =>
        {
            Some(Pasted::Image(Arc::new(image.clone())))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::ExternalPaths;

    use super::*;

    fn image(format: ImageFormat) -> Image {
        Image::from_bytes(format, vec![1, 2, 3])
    }

    #[test]
    fn copied_files_win_over_the_path_text_beside_them() {
        let item = ClipboardItem {
            entries: vec![
                ClipboardEntry::ExternalPaths(ExternalPaths(
                    vec![PathBuf::from("/tmp/a.pdf")].into(),
                )),
                ClipboardEntry::String(gpui_kit::ClipboardString::new("/tmp/a.pdf".into())),
            ],
        };
        assert_eq!(
            pasted(&item),
            Some(Pasted::Files(vec![PathBuf::from("/tmp/a.pdf")]))
        );
    }

    #[test]
    fn a_raster_image_alone_is_an_inline_paste() {
        for format in [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Tiff] {
            let item = ClipboardItem::new_image(&image(format));
            assert!(
                matches!(pasted(&item), Some(Pasted::Image(_))),
                "{format:?}"
            );
        }
    }

    #[test]
    fn text_vector_images_and_empty_images_stay_ordinary_pastes() {
        assert_eq!(pasted(&ClipboardItem::new_string("hi".into())), None);
        assert_eq!(
            pasted(&ClipboardItem::new_image(&image(ImageFormat::Svg))),
            None
        );
        let empty = Image::from_bytes(ImageFormat::Png, Vec::new());
        assert_eq!(pasted(&ClipboardItem::new_image(&empty)), None);
    }
}
