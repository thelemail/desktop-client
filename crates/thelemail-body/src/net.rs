use std::io::Cursor;
use std::sync::{Arc, Mutex};

use blitz_traits::net::{Bytes, NetHandler, NetProvider, Request};
use thelemail_render::{InlineParts, resolve_resource};

pub const MAX_RESOURCE_BYTES: usize = 32 << 20;
pub const MAX_IMAGE_SIDE: u32 = 16_384;
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetRequest {
    pub url: String,
    pub served: bool,
}

#[derive(Debug, Default)]
pub struct NetLog {
    requests: Mutex<Vec<NetRequest>>,
}

impl NetLog {
    fn record(&self, url: &str, served: bool) {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(NetRequest {
                url: url.chars().take(256).collect(),
                served,
            });
        }
    }

    pub fn requests(&self) -> Vec<NetRequest> {
        self.requests
            .lock()
            .map(|requests| requests.clone())
            .unwrap_or_default()
    }

    pub fn served(&self) -> usize {
        self.requests()
            .iter()
            .filter(|request| request.served)
            .count()
    }

    pub fn refused(&self) -> usize {
        self.requests()
            .iter()
            .filter(|request| !request.served)
            .count()
    }
}

pub(crate) struct MemoryOnly {
    pub log: Arc<NetLog>,
}

fn image_fits(data: &[u8]) -> bool {
    let Ok(reader) = image::ImageReader::new(Cursor::new(data)).with_guessed_format() else {
        return false;
    };
    if reader.format().is_none() {
        return true;
    }
    reader.into_dimensions().is_ok_and(|(width, height)| {
        width <= MAX_IMAGE_SIDE
            && height <= MAX_IMAGE_SIDE
            && u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS
    })
}

pub(crate) fn serve(url: &str) -> Option<Vec<u8>> {
    if !url
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
    {
        return None;
    }
    let none = InlineParts::new();
    let resource = resolve_resource(url, &none)?;
    let data = resource.data.into_owned();
    (data.len() <= MAX_RESOURCE_BYTES && image_fits(&data)).then_some(data)
}

impl NetProvider for MemoryOnly {
    fn fetch(&self, _doc_id: usize, request: Request, handler: Box<dyn NetHandler>) {
        let url = request.url.as_str().to_owned();
        match serve(&url) {
            Some(data) => {
                self.log.record(&url, true);
                handler.bytes(url, Bytes::from(data));
            }
            None => {
                self.log.record(&url, false);
                handler.error(url, "refused".to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_data_urls_are_served() {
        assert_eq!(serve("data:text/plain,a%20b").as_deref(), Some(&b"a b"[..]));
        for url in [
            "https://calloway.test/a.png",
            "http://127.0.0.1:9/x",
            "file:///etc/passwd",
            "cid:hero",
            "about:blank",
            "thelemail-body://message/doc",
            "blob:https://calloway.test/1",
        ] {
            assert_eq!(serve(url), None, "{url}");
        }
    }

    #[test]
    fn oversized_images_are_refused_before_decoding() {
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&100_000u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let crc = {
            let mut c = 0xFFFF_FFFFu32;
            for &byte in &png[12..] {
                c ^= u32::from(byte);
                for _ in 0..8 {
                    c = if c & 1 == 1 {
                        0xEDB8_8320 ^ (c >> 1)
                    } else {
                        c >> 1
                    };
                }
            }
            !c
        };
        png.extend_from_slice(&crc.to_be_bytes());
        assert!(!image_fits(&png));
        let small =
            "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
        assert!(serve(small).is_some());
    }
}
