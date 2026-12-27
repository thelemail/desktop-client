use std::io::Cursor;

use gpui_kit::{Pixels, Size, size};
use image::metadata::Orientation;
use image::{ImageDecoder as _, ImageReader};

pub fn natural(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    let turned = matches!(
        decoder.orientation().ok()?,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    Some(if turned {
        (height, width)
    } else {
        (width, height)
    })
}

pub fn fitted((width, height): (u32, u32), room: Pixels) -> Size<Pixels> {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let shown = room.min(gpui_kit::px(width));
    size(shown, shown * (height / width))
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    #[test]
    fn a_wide_picture_narrows_and_a_small_one_keeps_its_size() {
        assert_eq!(fitted((2400, 1500), px(600.)), size(px(600.), px(375.)));
        assert_eq!(fitted((320, 200), px(600.)), size(px(320.), px(200.)));
    }

    #[test]
    fn the_size_comes_from_the_header() {
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(40, 30)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert_eq!(natural(png.get_ref()), Some((40, 30)));
        assert_eq!(natural(b"not a picture"), None);
    }
}
