use crate::editor::Editor;
use crate::html::has_content;

#[derive(Clone, Copy, Debug)]
pub struct Quote<'a> {
    pub html: &'a str,
    pub text: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    pub text: String,
    pub html: Option<String>,
    pub sendable: bool,
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

pub fn compose_body(editor: &Editor, quote: Option<Quote<'_>>) -> Body {
    let html = editor.html();
    let text = editor.text();
    let trimmed = js_trim(&text);
    let (body, body_html) = match quote {
        Some(quote) => {
            let body = if trimmed.is_empty() {
                quote.text.to_owned()
            } else {
                format!("{trimmed}\n\n{}", quote.text)
            };
            let lead = if !trimmed.is_empty() || has_content(editor.doc().children()) {
                html.as_str()
            } else {
                ""
            };
            (body, format!("{lead}{}", quote.html))
        }
        None => (trimmed.to_owned(), html),
    };
    Body {
        text: body,
        html: (!body_html.is_empty()).then_some(body_html),
        sendable: !trimmed.is_empty() || quote.is_some(),
    }
}
