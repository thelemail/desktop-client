use std::sync::LazyLock;

use regex::Regex;

use crate::text::trim;
use crate::types::field;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub field: i64,
    pub text: String,
}

static QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*>").unwrap());
static ATTRIBUTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:wrote|schrieb|a écrit|escreveu|escribió|написал[аи]?)\s*:\s*$").unwrap()
});
static ORIGINAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*-{2,}\s*(?:original message|ursprüngliche nachricht|message d'origine|mensagem original|mensaje original)\s*-{2,}\s*$",
    )
    .unwrap()
});

fn is_signature(line: &str) -> bool {
    line == "--" || line == "-- "
}

pub fn regions(text: &str) -> Vec<Region> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut fields = vec![field::BODY; lines.len()];
    let mut mode = field::BODY;
    for i in 0..lines.len() {
        let line = lines[i];
        if mode != field::QUOTED && ORIGINAL.is_match(line) {
            mode = field::QUOTED;
        }
        if mode == field::QUOTED {
            fields[i] = field::QUOTED;
            continue;
        }
        if QUOTE.is_match(line) {
            fields[i] = field::QUOTED;
            let mut j = i as isize - 1;
            while j >= 0
                && trim(lines[j as usize]).is_empty()
                && fields[j as usize] != field::QUOTED
            {
                j -= 1;
            }
            if j >= 0
                && fields[j as usize] != field::QUOTED
                && ATTRIBUTION.is_match(lines[j as usize])
            {
                for f in fields.iter_mut().take(i).skip(j as usize) {
                    *f = field::QUOTED;
                }
            }
            continue;
        }
        if is_signature(line) {
            mode = field::SIGNATURE;
        }
        fields[i] = if mode == field::SIGNATURE {
            field::SIGNATURE
        } else {
            field::BODY
        };
    }
    let mut out: Vec<Region> = Vec::new();
    for (line, f) in lines.iter().zip(fields) {
        match out.last_mut() {
            Some(last) if last.field == f => {
                last.text.push('\n');
                last.text.push_str(line);
            }
            _ => out.push(Region {
                field: f,
                text: (*line).to_owned(),
            }),
        }
    }
    out.into_iter()
        .map(|r| Region {
            field: r.field,
            text: trim(&r.text).to_owned(),
        })
        .filter(|r| !r.text.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(text: &str) -> Vec<(i64, String)> {
        regions(text)
            .into_iter()
            .map(|r| (r.field, r.text))
            .collect()
    }

    #[test]
    fn splits_reply_quote_and_signature() {
        let text =
            "Sounds good.\r\n\r\nOn Mon, Ada wrote:\r\n> the plumber\r\n> came\r\n-- \r\nBram";
        assert_eq!(
            fields(text),
            vec![
                (field::BODY, "Sounds good.".into()),
                (
                    field::QUOTED,
                    "On Mon, Ada wrote:\n> the plumber\n> came".into()
                ),
                (field::SIGNATURE, "-- \nBram".into()),
            ]
        );
    }

    #[test]
    fn an_original_message_marker_quotes_the_rest() {
        let text = "Forwarding.\n----- Original Message -----\nFrom: Ada\n-- \nnot a signature";
        assert_eq!(
            fields(text),
            vec![
                (field::BODY, "Forwarding.".into()),
                (
                    field::QUOTED,
                    "----- Original Message -----\nFrom: Ada\n-- \nnot a signature".into()
                ),
            ]
        );
    }
}
