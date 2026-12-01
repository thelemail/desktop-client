use crate::document::{CSP, RenderedBody, base_style};
use crate::plain::{escape_html, plain_to_html};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrintHeaders {
    pub subject: String,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub date: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrintLabels<'a> {
    pub from: &'a str,
    pub to: &'a str,
    pub cc: &'a str,
    pub date: &'a str,
}

const PRINT_STYLE: &str = concat!(
    "@page{margin:16mm}",
    "body{padding:0}",
    ".print-head{margin:0 0 20px;padding:0 0 12px;border-bottom:1px solid #D4D3D1}",
    ".print-head h1{margin:0 0 10px;font-size:20px;line-height:1.3;font-weight:600}",
    ".print-head table{border-collapse:collapse;font-size:13px;line-height:1.5}",
    ".print-head th{padding:0 12px 0 0;text-align:left;font-weight:500;color:#62605D;vertical-align:top}",
    ".print-head td{padding:0;word-break:break-word}",
);

fn row(out: &mut String, label: &str, value: &str) {
    if value.trim().is_empty() {
        return;
    }
    out.push_str("<tr><th>");
    out.push_str(&escape_html(label));
    out.push_str("</th><td>");
    out.push_str(&escape_html(value));
    out.push_str("</td></tr>");
}

pub fn print_document(
    headers: &PrintHeaders,
    labels: PrintLabels<'_>,
    body: &RenderedBody,
) -> String {
    let mut head = String::from(r#"<header class="print-head">"#);
    if !headers.subject.trim().is_empty() {
        head.push_str("<h1>");
        head.push_str(&escape_html(&headers.subject));
        head.push_str("</h1>");
    }
    head.push_str("<table>");
    row(&mut head, labels.from, &headers.from);
    row(&mut head, labels.to, &headers.to);
    row(&mut head, labels.cc, &headers.cc);
    row(&mut head, labels.date, &headers.date);
    head.push_str("</table></header>");
    let content = match (&body.content_html, &body.content_text) {
        (Some(html), _) => html.clone(),
        (None, Some(text)) => format!(r#"<div class="plain">{}</div>"#, plain_to_html(text)),
        (None, None) => String::new(),
    };
    format!(
        r#"<!doctype html><html data-theme="light"><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="{}"><style>{}{PRINT_STYLE}</style></head><body>{head}<main>{content}</main></body></html>"#,
        escape_html(CSP),
        base_style(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{BodySource, RenderOptions, render_body};

    const LABELS: PrintLabels<'static> = PrintLabels {
        from: "From",
        to: "To",
        cc: "Cc",
        date: "Date",
    };

    fn headers() -> PrintHeaders {
        PrintHeaders {
            subject: "Plans <b>".to_owned(),
            from: "Ada Calloway <ada@calloway.test>".to_owned(),
            to: "ben@calloway.test".to_owned(),
            cc: String::new(),
            date: "1 Dec 2026, 10:00".to_owned(),
        }
    }

    #[test]
    fn headers_are_escaped_and_empty_rows_dropped() {
        let body = render_body(
            BodySource::Parts {
                html: None,
                text: Some("Hi\n\n> old"),
            },
            RenderOptions::default(),
        );
        let doc = print_document(&headers(), LABELS, &body);
        assert!(doc.contains("<h1>Plans &lt;b&gt;</h1>"));
        assert!(doc.contains("<th>From</th><td>Ada Calloway &lt;ada@calloway.test&gt;</td>"));
        assert!(!doc.contains("<th>Cc</th>"));
        assert!(doc.contains("&gt; old"), "quoted text prints expanded");
    }

    #[test]
    fn html_prints_the_sanitized_whole_body_under_the_reader_policy() {
        let body = render_body(
            BodySource::Parts {
                html: Some(
                    r#"<p>New</p><div class="gmail_quote">Old</div><img src="https://x.test/a.png"><script>x</script>"#,
                ),
                text: None,
            },
            RenderOptions::default(),
        );
        let doc = print_document(&headers(), LABELS, &body);
        assert!(doc.contains("New") && doc.contains("Old"));
        assert!(!doc.contains("x.test") && !doc.contains("<script"));
        assert!(doc.contains("script-src &#39;none&#39;"));
        assert!(doc.starts_with(r#"<!doctype html><html data-theme="light">"#));
    }
}
