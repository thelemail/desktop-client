use mail_parser::MessageParser;

pub fn decode_words(raw: &str) -> String {
    if !raw.contains("=?") {
        return raw.to_owned();
    }
    let line: String = raw
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    let header = format!("Subject: {line}\r\n\r\n");
    MessageParser::default()
        .parse_headers(header.as_bytes())
        .and_then(|m| m.subject().map(str::to_owned))
        .unwrap_or_else(|| raw.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_words_decode() {
        assert_eq!(decode_words("=?UTF-8?B?w6ljaG8=?="), "écho");
        assert_eq!(decode_words("=?ISO-8859-1?Q?caf=E9?= time"), "café time");
        assert_eq!(
            decode_words("=?UTF-8?Q?a?= =?UTF-8?Q?b?="),
            "ab",
            "whitespace between adjacent encoded words is dropped"
        );
        assert_eq!(decode_words("x =?UTF-8?Q?a_b?= y"), "x a b y");
    }

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(decode_words("  Hello  "), "  Hello  ");
        assert_eq!(decode_words(""), "");
    }
}
