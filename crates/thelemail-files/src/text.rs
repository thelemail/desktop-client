use std::sync::LazyLock;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};
use regex::Regex;

use crate::html::html_to_text;
use crate::js::{utf16_len, utf16_prefix};
use crate::{Chunker, Sink, State, Step, Stop, warning};

const SLICE: usize = 256 * 1024;

static XML_DECL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^<\?xml[^>]*encoding\s*=\s*["']([A-Za-z0-9._:-]+)["']"#).unwrap()
});

fn bom_of(bytes: &[u8]) -> Option<(&'static Encoding, usize)> {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        Some((UTF_8, 3))
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        Some((UTF_16LE, 2))
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        Some((UTF_16BE, 2))
    } else {
        None
    }
}

fn looks_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    let mut control = 0usize;
    for &b in head {
        if b == 0 {
            return true;
        }
        if b < 9 || (b > 13 && b < 32) {
            control += 1;
        }
    }
    !head.is_empty() && control as f64 / head.len() as f64 > 0.1
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

fn decoder(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.as_bytes()).filter(|e| e.name() != "replacement")
}

pub(crate) fn decode_text(bytes: &[u8], declared: Option<&str>, sink: &mut Sink) -> Step<String> {
    if let Some((encoding, skip)) = bom_of(bytes) {
        return Ok(encoding
            .decode_without_bom_handling(&bytes[skip..])
            .0
            .into_owned());
    }
    if looks_binary(bytes) {
        return Err(Stop(State::Unsupported));
    }
    let head = latin1(&bytes[..bytes.len().min(256)]);
    let label = declared
        .map(str::to_owned)
        .or_else(|| XML_DECL.captures(&head).map(|c| c[1].to_owned()));
    if let Some(label) = label {
        if let Some(encoding) = decoder(&label) {
            return Ok(encoding.decode_with_bom_removal(bytes).0.into_owned());
        }
        sink.warnings |= warning::CHARSET;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(_) => {
            sink.warnings |= warning::CHARSET;
            Ok(WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
                .into_owned())
        }
    }
}

fn split_lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                out.push(&text[start..i]);
                i += if bytes.get(i + 1) == Some(&b'\n') {
                    2
                } else {
                    1
                };
                start = i;
            }
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push(&text[start..]);
    out
}

fn line_place(from: usize, to: usize) -> String {
    if from == to {
        format!("line:{from}")
    } else {
        format!("lines:{from}-{to}")
    }
}

fn emit_lines(sink: &mut Sink, text: &str) -> Step {
    let lines = split_lines(text);
    let mut start = 0usize;
    let mut buffer: Vec<&str> = Vec::new();
    let mut length = 0usize;
    let flush = |sink: &mut Sink,
                 buffer: &mut Vec<&str>,
                 length: &mut usize,
                 start: usize,
                 end: usize|
     -> Step {
        if !buffer.is_empty() {
            sink.add(&line_place(start + 1, end), &buffer.join("\n"))?;
        }
        buffer.clear();
        *length = 0;
        Ok(())
    };
    for (i, line) in lines.iter().enumerate() {
        let mut line = *line;
        if length > 0 && length + utf16_len(line) > sink.limits.max_part {
            flush(sink, &mut buffer, &mut length, start, i)?;
            start = i;
        }
        if buffer.is_empty() {
            start = i;
        }
        while utf16_len(line) > SLICE {
            let head = utf16_prefix(line, SLICE);
            sink.add(&line_place(i + 1, i + 1), head)?;
            line = &line[head.len()..];
        }
        buffer.push(line);
        length += utf16_len(line) + 1;
    }
    flush(sink, &mut buffer, &mut length, start, lines.len())
}

pub(crate) fn extract_plain(bytes: &[u8], charset: Option<&str>, sink: &mut Sink) -> Step {
    let text = decode_text(bytes, charset, sink)?;
    emit_lines(sink, &text)
}

pub(crate) fn extract_html(bytes: &[u8], charset: Option<&str>, sink: &mut Sink) -> Step {
    let mut chunks = Chunker::new("html");
    let text = html_to_text(&decode_text(bytes, charset, sink)?);
    for paragraph in text.split('\n').filter(|p| !p.is_empty()) {
        chunks.line(sink, paragraph)?;
    }
    chunks.flush(sink)
}
