use encoding_rs::{UTF_8, UTF_16BE, UTF_16LE};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::js::{is_space, utf16_len};
use crate::{Sink, State, Step, Stop};

pub(crate) type Attrs = Vec<(String, String)>;

pub(crate) trait Visitor {
    fn open(&mut self, sink: &mut Sink, name: &str, attrs: &Attrs) -> Step;
    fn close(&mut self, sink: &mut Sink, name: &str) -> Step;
    fn text(&mut self, sink: &mut Sink, text: &str) -> Step;
}

pub(crate) fn local_name(name: &str) -> &str {
    name.split_once(':').map_or(name, |(_, local)| local)
}

pub(crate) fn attr<'a>(attrs: &'a Attrs, name: &str, prefixed: bool) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| {
            if prefixed {
                k.contains(':') && local_name(k) == name
            } else {
                k == name
            }
        })
        .map(|(_, v)| v.as_str())
}

fn decode_xml(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) {
        return UTF_16LE
            .decode_without_bom_handling(&bytes[2..])
            .0
            .into_owned();
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        return UTF_16BE
            .decode_without_bom_handling(&bytes[2..])
            .0
            .into_owned();
    }
    UTF_8.decode_with_bom_removal(bytes).0.into_owned()
}

const MALFORMED: Stop = Stop(State::Malformed);

fn attributes(start: &BytesStart<'_>) -> Step<Attrs> {
    let mut out: Attrs = Vec::new();
    for attr in start.attributes().with_checks(false) {
        let attr = attr.map_err(|_| MALFORMED)?;
        let key = attr.key.as_ref().to_owned();
        let value = unescape(&attr.value)?;
        if !out.iter().any(|(k, _)| *k == key) {
            out.push((key, value));
        }
    }
    Ok(out)
}

fn char_ref(body: &str) -> Step<char> {
    let number = body.strip_prefix('#').ok_or(MALFORMED)?;
    let code = match number
        .strip_prefix('x')
        .or_else(|| number.strip_prefix('X'))
    {
        Some(hex) if !hex.is_empty() => u32::from_str_radix(hex, 16),
        _ if !number.is_empty() => number.parse::<u32>(),
        _ => return Err(MALFORMED),
    }
    .map_err(|_| MALFORMED)?;
    char::from_u32(code).ok_or(MALFORMED)
}

fn entity(name: &str) -> Step<char> {
    Ok(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        other => char_ref(other)?,
    })
}

fn unescape(raw: &str) -> Step<String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at + 1..];
        let end = tail.find(';').ok_or(MALFORMED)?;
        out.push(entity(&tail[..end])?);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct Walk<'v, V: Visitor> {
    visitor: &'v mut V,
    depth: usize,
    node: usize,
    pending: String,
}

impl<V: Visitor> Walk<'_, V> {
    fn flush(&mut self, sink: &mut Sink) -> Step {
        if self.pending.is_empty() {
            return Ok(());
        }
        let text = std::mem::take(&mut self.pending);
        if self.depth == 0 {
            if text.chars().all(is_space) {
                return Ok(());
            }
            return Err(MALFORMED);
        }
        self.node += utf16_len(&text);
        if self.node > sink.limits.max_node {
            return Err(Stop(State::Partial));
        }
        self.visitor.text(sink, &text)
    }

    fn open(&mut self, sink: &mut Sink, start: &BytesStart<'_>) -> Step<String> {
        self.flush(sink)?;
        self.node = 0;
        self.depth += 1;
        if self.depth > sink.limits.max_depth {
            return Err(Stop(State::Partial));
        }
        let name = start.name().as_ref().to_owned();
        let attrs = attributes(start)?;
        self.visitor.open(sink, local_name(&name), &attrs)?;
        Ok(name)
    }

    fn close(&mut self, sink: &mut Sink, name: &str) -> Step {
        self.flush(sink)?;
        self.node = 0;
        self.depth = self.depth.saturating_sub(1);
        self.visitor.close(sink, local_name(name))
    }
}

pub(crate) fn walk(bytes: &[u8], sink: &mut Sink, visitor: &mut impl Visitor) -> Step {
    let text = decode_xml(bytes);
    let mut reader = Reader::from_str(&text);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = true;
    let mut walk = Walk {
        visitor,
        depth: 0,
        node: 0,
        pending: String::new(),
    };
    loop {
        match reader.read_event().map_err(|_| MALFORMED)? {
            Event::Start(start) => {
                walk.open(sink, &start)?;
            }
            Event::Empty(start) => {
                let name = walk.open(sink, &start)?;
                walk.close(sink, &name)?;
            }
            Event::End(end) => {
                let name = end.name().as_ref().to_owned();
                if walk.depth == 0 {
                    return Err(MALFORMED);
                }
                walk.close(sink, &name)?;
            }
            Event::Text(t) => walk.pending.push_str(&t.into_inner()),
            Event::GeneralRef(r) => walk.pending.push(entity(&r.into_inner())?),
            Event::CData(c) => {
                walk.flush(sink)?;
                walk.pending.push_str(&c.into_inner());
                walk.flush(sink)?;
            }
            Event::DocType(_) => return Err(MALFORMED),
            Event::Eof => break,
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
        }
    }
    walk.flush(sink)?;
    if walk.depth > 0 {
        return Err(MALFORMED);
    }
    Ok(())
}
