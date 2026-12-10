use gpui_kit::{Context, Task, Window};
use thelemail_core::mailbox::MailRow;
use thelemail_core::mailbox::row::{Recipient, RecipientKind};
use thelemail_i18n::dates::{format_clock, format_date_long};
use thelemail_i18n::m;
use thelemail_render::{PrintHeaders, PrintLabels, focus_id_of, print_document};

#[cfg(target_os = "macos")]
use super::web_body::{self, WebEvent};
use super::{BodyState, Reader, view};

pub struct Printer {
    _view: gpui_webview::WebView,
    _pump: Task<()>,
}

fn party(display: &str, address: &str) -> String {
    match (display.trim(), address.trim()) {
        ("", address) => address.to_owned(),
        (display, "") => display.to_owned(),
        (display, address) if display.eq_ignore_ascii_case(address) => address.to_owned(),
        (display, address) => format!("{display} <{address}>"),
    }
}

fn recipients(list: &[Recipient], kind: RecipientKind) -> String {
    list.iter()
        .filter(|r| r.kind == kind)
        .map(|r| party(&r.display, &r.address))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Reader {
    pub(super) fn print_target(&self) -> Option<(MailRow, String)> {
        let open = self.open.as_ref()?;
        let id = match open.thread() {
            Some(view) if view.entries.len() > 1 => {
                let entries = view::fold_entries(view);
                focus_id_of(&entries, Some(&open.id))
                    .map(str::to_owned)
                    .unwrap_or_else(|| open.id.clone())
            }
            _ => open.id.clone(),
        };
        let row = open
            .thread()
            .and_then(|t| t.entries.iter().find(|e| e.row.id == id))
            .map(|e| e.row.clone())
            .or_else(|| open.row.clone().filter(|row| row.id == id))?;
        Some((row, id))
    }

    pub(super) fn printable(&self) -> bool {
        self.print_target().is_some_and(|(_, id)| {
            matches!(
                self.open.as_ref().and_then(|o| o.bodies.get(&id)),
                Some(BodyState::Ready(_))
            )
        })
    }

    pub(crate) fn print_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, id)) = self.print_target() else {
            return;
        };
        let Some(BodyState::Ready(body)) = self.open.as_ref().and_then(|o| o.bodies.get(&id))
        else {
            return;
        };
        let headers = PrintHeaders {
            subject: row.subject.clone(),
            from: party(&row.from, &row.from_addr),
            to: recipients(&row.recipients, RecipientKind::To),
            cc: recipients(&row.recipients, RecipientKind::Cc),
            date: format!(
                "{}, {}",
                format_date_long(row.epoch, &self.style),
                format_clock(row.epoch, &self.style)
            ),
        };
        let labels = PrintLabels {
            from: m::mail_compose_from(),
            to: m::mail_recip_to(),
            cc: m::mail_recip_cc(),
            date: m::desktop_print_date(),
        };
        let html = print_document(&headers, labels, &body.rendered);
        #[cfg(target_os = "macos")]
        if !super::web_mac::rules_ready() {
            let (tx, rx) = async_channel::bounded::<bool>(1);
            super::web_mac::with_rules(move |ok| {
                let _ = tx.try_send(ok);
            });
            cx.spawn_in(window, async move |this, cx| {
                if rx.recv().await.unwrap_or(false) {
                    let _ = this.update_in(cx, |reader, window, cx| {
                        reader.printer = reader.build_printer(html, window, cx);
                    });
                }
            })
            .detach();
            return;
        }
        self.printer = self.build_printer(html, window, cx);
    }

    #[cfg(target_os = "macos")]
    fn build_printer(
        &mut self,
        html: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Printer> {
        use wry::WebViewExtMacOS as _;
        let uri = format!("{}://message/print", web_body::SCHEME);
        let (tx, rx) = async_channel::unbounded();
        let (builder, _) = web_body::builder(Some((uri.clone(), html)), Some(tx));
        let mut view = gpui_webview::WebView::build(builder, window, cx)
            .inspect_err(|err| tracing::warn!("reader: the print view did not open: {err}"))
            .ok()?;
        if !super::web_mac::attach_rules(&view.raw().webview()) {
            return None;
        }
        view.hide();
        let _ = view.raw().set_bounds(wry::Rect {
            position: wry::dpi::LogicalPosition::new(-20_000.0, 0.0).into(),
            size: wry::dpi::LogicalSize::new(720.0, 1000.0).into(),
        });
        let raw = view.handle();
        let _ = raw.raw().load_url(&uri);
        let pump = cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                match event {
                    WebEvent::Loaded(url) if url == uri => {
                        if let Err(err) = raw.raw().print_with_options(&wry::PrintOptions {
                            margins: wry::PrintMargin {
                                top: 0.0,
                                right: 0.0,
                                bottom: 0.0,
                                left: 0.0,
                            },
                        }) {
                            tracing::warn!("reader: printing failed: {err}");
                        }
                        break;
                    }
                    WebEvent::Open(url) => {
                        let _ = this.update(cx, |reader, cx| reader.follow_link(&url, cx));
                    }
                    WebEvent::Loaded(_) => {}
                }
            }
        });
        Some(Printer {
            _view: view,
            _pump: pump,
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn build_printer(
        &mut self,
        _: String,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Printer> {
        None
    }
}
