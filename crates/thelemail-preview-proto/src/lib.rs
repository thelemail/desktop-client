use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub const MAX_INPUT: usize = 25 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 16_000_000;
pub const MAX_PAGES: usize = 10_000;
pub const MAX_SCALE: f32 = 8.0;
pub const MAX_HEADER: usize = 4096;
pub const MAX_BITMAP: usize = MAX_PIXELS as usize * 4;
pub const MAX_SIZES: usize = MAX_PAGES * 8;
pub const MAX_EXTRACTED: usize = 64 * 1024 * 1024;
pub const MAX_NAME: usize = 256;
pub const MAX_MIME: usize = 128;
pub const MAX_TESSDATA: usize = 16 * 1024 * 1024;
pub const MAX_LANGS: usize = 32;
pub const MAX_RECOGNIZED: usize = 4 * 1024 * 1024;
pub const OCR_LANGS: [&str; 5] = ["eng", "por", "rus", "fra", "deu"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Open {
        bytes: u32,
    },
    Extract {
        bytes: u32,
        filename: String,
        mime: String,
    },
    Render {
        id: u64,
        page: u32,
        scale: f32,
    },
    Cancel {
        id: u64,
    },
    Tessdata {
        lang: String,
        bytes: u32,
    },
    Scan {
        bytes: u32,
        filename: String,
        mime: String,
        langs: String,
    },
    Next {
        from: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reply {
    Ready { confined: bool },
    Opened { pages: u32 },
    Password,
    Failed,
    Page { id: u64, width: u32, height: u32 },
    PageFailed { id: u64 },
    Extracted { bytes: u32 },
    Scanning,
    Recognized { bytes: u32 },
    OcrUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum OcrPage {
    Page {
        page: u32,
        pages: u32,
        text: String,
        confidence: u32,
        reduced: bool,
        image: bool,
    },
    Done {
        pages: u32,
    },
    Limit,
    Malformed,
    PasswordRequired,
    Unsupported,
}

impl Request {
    pub fn max_payload(&self) -> usize {
        match self {
            Request::Open { bytes }
            | Request::Extract { bytes, .. }
            | Request::Scan { bytes, .. } => (*bytes as usize).min(MAX_INPUT),
            Request::Tessdata { bytes, .. } => (*bytes as usize).min(MAX_TESSDATA),
            _ => 0,
        }
    }
}

impl Reply {
    pub fn expected_payload(&self) -> Option<usize> {
        match self {
            Reply::Opened { pages } => {
                let pages = *pages as usize;
                (pages <= MAX_PAGES).then_some(pages * 8)
            }
            Reply::Page { width, height, .. } => {
                let pixels = u64::from(*width) * u64::from(*height);
                (pixels > 0 && pixels <= MAX_PIXELS).then_some(pixels as usize * 4)
            }
            Reply::Extracted { bytes } => {
                let bytes = *bytes as usize;
                (bytes <= MAX_EXTRACTED).then_some(bytes)
            }
            Reply::Recognized { bytes } => {
                let bytes = *bytes as usize;
                (bytes <= MAX_RECOGNIZED).then_some(bytes)
            }
            _ => Some(0),
        }
    }
}

pub fn write_frame<W: Write, T: Serialize>(
    out: &mut W,
    header: &T,
    payload: &[u8],
) -> io::Result<()> {
    let head = serde_json::to_vec(header).map_err(io::Error::other)?;
    if head.len() > MAX_HEADER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "header too large",
        ));
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "payload too large"))?;
    out.write_all(&(head.len() as u32).to_le_bytes())?;
    out.write_all(&head)?;
    out.write_all(&payload_len.to_le_bytes())?;
    out.write_all(payload)?;
    out.flush()
}

fn read_len<R: Read>(input: &mut R, eof_ok: bool) -> io::Result<Option<usize>> {
    let mut buf = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        match input.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 && eof_ok => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(Some(u32::from_le_bytes(buf) as usize))
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

pub fn read_frame<R: Read, T: DeserializeOwned>(
    input: &mut R,
    max_payload: impl FnOnce(&T) -> Option<usize>,
) -> io::Result<Option<(T, Vec<u8>)>> {
    let Some(head_len) = read_len(input, true)? else {
        return Ok(None);
    };
    if head_len == 0 || head_len > MAX_HEADER {
        return Err(invalid("bad header length"));
    }
    let mut head = vec![0u8; head_len];
    input.read_exact(&mut head)?;
    let header: T = serde_json::from_slice(&head).map_err(|_| invalid("bad header"))?;
    let payload_len = read_len(input, false)?.ok_or_else(|| invalid("missing payload"))?;
    let limit = max_payload(&header).ok_or_else(|| invalid("bad payload"))?;
    if payload_len > limit {
        return Err(invalid("payload too large"));
    }
    let mut payload = Vec::new();
    payload
        .try_reserve_exact(payload_len)
        .map_err(|_| invalid("payload too large"))?;
    payload.resize(payload_len, 0);
    input.read_exact(&mut payload)?;
    Ok(Some((header, payload)))
}

pub fn read_request<R: Read>(input: &mut R) -> io::Result<Option<(Request, Vec<u8>)>> {
    let frame = read_frame(input, |r: &Request| Some(r.max_payload()))?;
    if let Some((request, payload)) = &frame
        && request.max_payload() != payload.len()
    {
        return Err(invalid("payload length mismatch"));
    }
    Ok(frame)
}

pub fn read_reply<R: Read>(input: &mut R) -> io::Result<Option<(Reply, Vec<u8>)>> {
    let frame = read_frame(input, |r: &Reply| r.expected_payload())?;
    if let Some((reply, payload)) = &frame
        && reply.expected_payload() != Some(payload.len())
    {
        return Err(invalid("payload length mismatch"));
    }
    Ok(frame)
}

pub fn ocr_langs(langs: &str) -> Vec<&'static str> {
    let wanted: Vec<&str> = langs.split('+').collect();
    let picked: Vec<&'static str> = OCR_LANGS
        .iter()
        .copied()
        .filter(|l| wanted.contains(l))
        .collect();
    if picked.is_empty() {
        OCR_LANGS.to_vec()
    } else {
        picked
    }
}

pub fn clip(value: &str, max: usize) -> String {
    let mut end = value.len().min(max);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

pub fn encode_sizes(sizes: &[(f32, f32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sizes.len() * 8);
    for (w, h) in sizes {
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
    }
    out
}

pub fn decode_sizes(payload: &[u8]) -> Option<Vec<(f32, f32)>> {
    let (chunks, rest) = payload.as_chunks::<8>();
    if !rest.is_empty() {
        return None;
    }
    chunks
        .iter()
        .map(|c| {
            let w = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            let h = f32::from_le_bytes([c[4], c[5], c[6], c[7]]);
            (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
        })
        .collect()
}

pub fn fit_pixels(width: f32, height: f32, scale: f32) -> Option<(u32, u32)> {
    if !(width.is_finite() && height.is_finite() && scale.is_finite()) {
        return None;
    }
    if width <= 0.0 || height <= 0.0 || scale <= 0.0 {
        return None;
    }
    let scale = scale.min(MAX_SCALE) as f64;
    let (w, h) = (f64::from(width) * scale, f64::from(height) * scale);
    let shrink = (MAX_PIXELS as f64 / (w * h)).sqrt().min(1.0);
    let (w, h) = ((w * shrink).floor(), (h * shrink).floor());
    if w < 1.0 || h < 1.0 || w > f64::from(u16::MAX) || h > f64::from(u16::MAX) {
        return None;
    }
    Some((w as u32, h as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_languages_narrow_in_pack_order() {
        assert_eq!(ocr_langs(""), OCR_LANGS);
        assert_eq!(ocr_langs("deu+eng"), ["eng", "deu"]);
        assert_eq!(ocr_langs("xx+rus"), ["rus"]);
        assert_eq!(ocr_langs("xx"), OCR_LANGS);
    }

    fn roundtrip_request(req: Request, payload: &[u8]) -> (Request, Vec<u8>) {
        let mut buf = Vec::new();
        write_frame(&mut buf, &req, payload).unwrap();
        read_request(&mut buf.as_slice()).unwrap().unwrap()
    }

    #[test]
    fn scan_requests_round_trip() {
        let tessdata = Request::Tessdata {
            lang: "eng".into(),
            bytes: 3,
        };
        assert_eq!(
            roundtrip_request(tessdata.clone(), b"abc"),
            (tessdata, b"abc".to_vec())
        );
        let scan = Request::Scan {
            bytes: 4,
            filename: "scan.pdf".into(),
            mime: "application/pdf".into(),
            langs: "eng+deu".into(),
        };
        assert_eq!(
            roundtrip_request(scan.clone(), b"%PDF"),
            (scan, b"%PDF".to_vec())
        );
        let next = Request::Next { from: 3 };
        assert_eq!(roundtrip_request(next.clone(), &[]), (next, Vec::new()));
    }

    #[test]
    fn tessdata_and_recognized_payloads_are_capped() {
        let mut buf = Vec::new();
        let head = serde_json::to_vec(&Request::Tessdata {
            lang: "eng".into(),
            bytes: u32::MAX,
        })
        .unwrap();
        buf.extend_from_slice(&(head.len() as u32).to_le_bytes());
        buf.extend_from_slice(&head);
        buf.extend_from_slice(&((MAX_TESSDATA + 1) as u32).to_le_bytes());
        assert!(read_request(&mut buf.as_slice()).is_err());
        assert_eq!(
            Reply::Recognized {
                bytes: (MAX_RECOGNIZED + 1) as u32
            }
            .expected_payload(),
            None
        );
    }

    #[test]
    fn ocr_pages_use_the_web_shape() {
        let page = OcrPage::Page {
            page: 2,
            pages: 3,
            text: "Rechnung".into(),
            confidence: 91,
            reduced: false,
            image: false,
        };
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            r#"{"state":"page","page":2,"pages":3,"text":"Rechnung","confidence":91,"reduced":false,"image":false}"#
        );
        assert_eq!(
            serde_json::from_str::<OcrPage>(r#"{"state":"password_required"}"#).unwrap(),
            OcrPage::PasswordRequired
        );
    }

    #[test]
    fn requests_round_trip() {
        assert_eq!(
            roundtrip_request(Request::Open { bytes: 4 }, b"%PDF"),
            (Request::Open { bytes: 4 }, b"%PDF".to_vec())
        );
        let render = Request::Render {
            id: 7,
            page: 2,
            scale: 1.5,
        };
        assert_eq!(roundtrip_request(render.clone(), &[]), (render, Vec::new()));
    }

    #[test]
    fn replies_round_trip_with_their_payload() {
        let mut buf = Vec::new();
        let page = Reply::Page {
            id: 1,
            width: 2,
            height: 3,
        };
        write_frame(&mut buf, &page, &[9u8; 24]).unwrap();
        write_frame(&mut buf, &Reply::Password, &[]).unwrap();
        let mut input = buf.as_slice();
        assert_eq!(
            read_reply(&mut input).unwrap().unwrap(),
            (page, vec![9u8; 24])
        );
        assert_eq!(
            read_reply(&mut input).unwrap().unwrap(),
            (Reply::Password, Vec::new())
        );
        assert!(read_reply(&mut input).unwrap().is_none());
    }

    #[test]
    fn a_bitmap_of_the_wrong_size_is_refused() {
        let mut buf = Vec::new();
        write_frame(
            &mut buf,
            &Reply::Page {
                id: 1,
                width: 2,
                height: 3,
            },
            &[0u8; 23],
        )
        .unwrap();
        assert!(read_reply(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn a_payload_on_a_request_without_one_is_refused() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &Request::Cancel { id: 1 }, &[1]).unwrap();
        assert!(read_request(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn oversized_and_truncated_frames_are_refused() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&(MAX_HEADER as u32 + 1).to_le_bytes());
        assert!(read_request(&mut buf.as_slice()).is_err());

        let mut buf = Vec::new();
        write_frame(&mut buf, &Request::Open { bytes: 16 }, &[0u8; 16]).unwrap();
        buf.truncate(buf.len() - 1);
        assert!(read_request(&mut buf.as_slice()).is_err());

        let head = serde_json::to_vec(&Request::Open { bytes: u32::MAX }).unwrap();
        let mut buf = Vec::new();
        buf.extend_from_slice(&(head.len() as u32).to_le_bytes());
        buf.extend_from_slice(&head);
        buf.extend_from_slice(&(MAX_INPUT as u32 + 1).to_le_bytes());
        assert!(read_request(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn extraction_round_trips_with_its_payload() {
        let request = Request::Extract {
            bytes: 4,
            filename: "notes.txt".into(),
            mime: "text/plain".into(),
        };
        assert_eq!(
            roundtrip_request(request.clone(), b"tide"),
            (request, b"tide".to_vec())
        );
        let mut buf = Vec::new();
        write_frame(&mut buf, &Reply::Extracted { bytes: 2 }, b"{}").unwrap();
        assert_eq!(
            read_reply(&mut buf.as_slice()).unwrap().unwrap(),
            (Reply::Extracted { bytes: 2 }, b"{}".to_vec())
        );
    }

    #[test]
    fn oversized_extraction_replies_are_refused() {
        let head = serde_json::to_vec(&Reply::Extracted {
            bytes: MAX_EXTRACTED as u32 + 1,
        })
        .unwrap();
        let mut buf = Vec::new();
        buf.extend_from_slice(&(head.len() as u32).to_le_bytes());
        buf.extend_from_slice(&head);
        buf.extend_from_slice(&0u32.to_le_bytes());
        assert!(read_reply(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn clipping_keeps_whole_characters() {
        assert_eq!(clip("Grüße.pdf", 3), "Gr");
        assert_eq!(clip("short", 64), "short");
    }

    #[test]
    fn unknown_messages_are_refused() {
        let head = br#"{"type":"open","bytes":0,"path":"/etc/passwd"}"#;
        let mut buf = Vec::new();
        buf.extend_from_slice(&(head.len() as u32).to_le_bytes());
        buf.extend_from_slice(head);
        buf.extend_from_slice(&0u32.to_le_bytes());
        assert!(read_request(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn page_counts_above_the_cap_are_refused() {
        let mut buf = Vec::new();
        let pages = MAX_PAGES as u32 + 1;
        write_frame(&mut buf, &Reply::Opened { pages }, &[]).unwrap();
        assert!(read_reply(&mut buf.as_slice()).is_err());
    }

    #[test]
    fn sizes_round_trip_and_reject_nonsense() {
        let sizes = vec![(612.0, 792.0), (595.0, 842.0)];
        assert_eq!(decode_sizes(&encode_sizes(&sizes)), Some(sizes));
        assert_eq!(decode_sizes(&encode_sizes(&[(f32::NAN, 1.0)])), None);
        assert_eq!(decode_sizes(&encode_sizes(&[(0.0, 1.0)])), None);
        assert_eq!(decode_sizes(&[0u8; 7]), None);
    }

    #[test]
    fn pixels_are_capped_keeping_the_aspect() {
        assert_eq!(fit_pixels(612.0, 792.0, 2.0), Some((1224, 1584)));
        let (w, h) = fit_pixels(10_000.0, 10_000.0, 4.0).unwrap();
        assert!(u64::from(w) * u64::from(h) <= MAX_PIXELS);
        assert_eq!(w, h);
        assert_eq!(fit_pixels(612.0, 792.0, f32::INFINITY), None);
        assert_eq!(fit_pixels(612.0, 0.0, 1.0), None);
        assert_eq!(fit_pixels(1.0, 100_000.0, 1.0), None);
    }
}
