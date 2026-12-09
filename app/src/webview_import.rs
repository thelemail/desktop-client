use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{AnyWindowHandle, App, AppContext as _, AsyncApp};
use gpui_webview::WebView;
use thelemail_core::Core;
use thelemail_core::webview_import::{self, Dump, Stage};
use wry::WebViewBuilder;
use wry::http::{Request, Response, StatusCode, header};

use crate::services::Services;
use crate::{appearance, language, window};

const PAGE: &[u8] = include_bytes!("../assets/webview-import/index.html");
const SCRIPT: &[u8] = include_bytes!("../assets/webview-import/read.js");
const CSP: &str = "default-src 'none'; script-src 'self'";
const SCHEME: &str = "tauri";
const START: &str = "tauri://localhost/";
const ORIGINS: [&str; 2] = ["tauri://localhost/", "http://tauri.localhost/"];
const TIMEOUT: Duration = Duration::from_secs(10);

pub fn begin(stage: Stage, cx: &mut App) {
    match stage {
        Stage::Pending => import(cx),
        Stage::Imported => {
            start_core(cx);
            clear(cx);
        }
        Stage::Cleared => start_core(cx),
    }
}

fn start_core(cx: &mut App) {
    {
        let services = cx.global::<Services>();
        let _enter = services.runtime().enter();
        services.core().start();
    }
    crate::gate::start(cx);
}

fn import(cx: &mut App) {
    let Some(handle) = window::main_handle(cx) else {
        start_core(cx);
        return;
    };
    let core = cx.global::<Services>().core().clone();
    let runtime = cx.global::<Services>().runtime().clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let (tx, rx) = async_channel::bounded::<Option<String>>(2);
        let Some(webview) = build(handle, tx.clone(), cx).await else {
            cx.update(start_core);
            return;
        };
        let timer = cx.background_executor().timer(TIMEOUT);
        cx.background_spawn(async move {
            timer.await;
            let _ = tx.send(None).await;
        })
        .detach();

        let raw = rx.recv().await.ok().flatten();
        drop(webview);
        let imported = match raw {
            Some(raw) => run(core, runtime, raw).await,
            None => {
                tracing::warn!("webview import: the old webview did not answer in time");
                false
            }
        };
        cx.update(|cx| {
            appearance::init(cx);
            language::init(cx);
            start_core(cx);
            if imported {
                clear(cx);
            }
        });
    })
    .detach();
}

async fn run(core: Arc<Core>, runtime: tokio::runtime::Handle, raw: String) -> bool {
    let dump = match serde_json::from_str::<Dump>(&raw) {
        Ok(dump) => dump,
        Err(err) => {
            tracing::warn!("webview import: unreadable dump: {err}");
            Dump::default()
        }
    };
    let outcome = runtime
        .spawn_blocking(move || {
            webview_import::import(&core, &dump)?;
            webview_import::mark(Stage::Imported).map_err(|e| e.to_string())
        })
        .await;
    match outcome {
        Ok(Ok(())) => true,
        Ok(Err(err)) => {
            tracing::warn!("webview import: will retry at the next launch: {err}");
            false
        }
        Err(err) => {
            tracing::warn!("webview import: the import task failed: {err}");
            false
        }
    }
}

struct Hidden {
    _webview: WebView,
    #[cfg(windows)]
    _context: wry::WebContext,
}

async fn build(
    handle: AnyWindowHandle,
    tx: async_channel::Sender<Option<String>>,
    cx: &mut AsyncApp,
) -> Option<Hidden> {
    #[cfg(windows)]
    let mut context = wry::WebContext::new(Some(thelemail_core::paths::data_root()));
    #[cfg(windows)]
    let opened = open(handle, &mut context, tx, cx).await;
    #[cfg(not(windows))]
    let opened = handle
        .update(cx, |_, window, cx| {
            WebView::build(configure(WebViewBuilder::new(), tx), window, cx)
        })
        .map_err(|err| format!("the main window is gone: {err}"))
        .and_then(|built| built.map_err(|err| format!("the old webview could not open: {err}")));
    match opened {
        Ok(mut webview) => {
            webview.hide();
            Some(Hidden {
                _webview: webview,
                #[cfg(windows)]
                _context: context,
            })
        }
        Err(err) => {
            tracing::warn!("webview import: {err}");
            None
        }
    }
}

#[cfg(windows)]
async fn open(
    handle: AnyWindowHandle,
    context: &mut wry::WebContext,
    tx: async_channel::Sender<Option<String>>,
    cx: &mut AsyncApp,
) -> Result<WebView, String> {
    use raw_window_handle::HasWindowHandle;
    use wry::WebViewBuilderExtWindows as _;

    let parent = handle
        .update(cx, |_, window, _| {
            HasWindowHandle::window_handle(window).map(|h| Parent(h.as_raw()))
        })
        .map_err(|err| format!("the main window is gone: {err}"))?
        .map_err(|err| format!("the main window has no handle: {err}"))?;
    let webview = configure(WebViewBuilder::new_with_web_context(context), tx)
        .with_https_scheme(false)
        .build_as_child_async(&parent)
        .await
        .map_err(|err| format!("the old webview could not open: {err}"))?;
    handle
        .update(cx, |_, window, cx| WebView::new(webview, window, cx))
        .map_err(|err| format!("the main window is gone: {err}"))
}

#[cfg(windows)]
struct Parent(raw_window_handle::RawWindowHandle);

#[cfg(windows)]
impl raw_window_handle::HasWindowHandle for Parent {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        Ok(unsafe { raw_window_handle::WindowHandle::borrow_raw(self.0) })
    }
}

fn configure<'a>(
    builder: WebViewBuilder<'a>,
    tx: async_channel::Sender<Option<String>>,
) -> WebViewBuilder<'a> {
    builder
        .with_visible(false)
        .with_incognito(false)
        .with_devtools(false)
        .with_custom_protocol(SCHEME.to_owned(), |_, request| serve(&request))
        .with_navigation_handler(|url| allowed(&url))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .with_ipc_handler(move |request: Request<String>| {
            if allowed(&request.uri().to_string()) {
                let _ = tx.try_send(Some(request.into_body()));
            }
        })
        .with_url(START)
}

fn allowed(url: &str) -> bool {
    ORIGINS.iter().any(|origin| url.starts_with(origin))
}

fn serve(request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let (body, kind) = match request.uri().path() {
        "/" | "/index.html" => (PAGE, "text/html; charset=utf-8"),
        "/read.js" => (SCRIPT, "text/javascript; charset=utf-8"),
        _ => {
            return Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Cow::Borrowed(&[][..]))
                .unwrap_or_default();
        }
    };
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CONTENT_SECURITY_POLICY, CSP)
        .header(header::CACHE_CONTROL, "no-store")
        .body(Cow::Borrowed(body))
        .unwrap_or_default()
}

fn clear(cx: &mut App) {
    let (tx, rx) = async_channel::bounded::<bool>(1);
    clear_store(tx, cx);
    let runtime = cx.global::<Services>().runtime().clone();
    cx.spawn(async move |_| {
        if !rx.recv().await.unwrap_or(false) {
            tracing::warn!("webview import: old webview data stays until the next launch");
            return;
        }
        let marked = runtime
            .spawn_blocking(|| webview_import::mark(Stage::Cleared))
            .await;
        if !matches!(marked, Ok(Ok(()))) {
            tracing::warn!("webview import: marking the old webview data cleared failed");
        }
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn clear_store(tx: async_channel::Sender<bool>, _: &mut App) {
    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2_foundation::NSDate;
    use objc2_web_kit::WKWebsiteDataStore;

    let Some(mtm) = MainThreadMarker::new() else {
        let _ = tx.try_send(false);
        return;
    };
    let done = RcBlock::new(move || {
        let _ = tx.try_send(true);
    });
    unsafe {
        let store = WKWebsiteDataStore::defaultDataStore(mtm);
        let types = WKWebsiteDataStore::allWebsiteDataTypes(mtm);
        store.removeDataOfTypes_modifiedSince_completionHandler(
            &types,
            &NSDate::distantPast(),
            &done,
        );
    }
}

#[cfg(windows)]
fn clear_store(tx: async_channel::Sender<bool>, cx: &mut App) {
    const ATTEMPTS: u32 = 20;
    const PAUSE: Duration = Duration::from_millis(500);
    let root = thelemail_core::paths::data_root();
    let dir = root.join("EBWebView");
    let executor = cx.background_executor().clone();
    cx.background_spawn(async move {
        for _ in 0..ATTEMPTS {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => {
                    let _ = tx.send(true).await;
                    return;
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let _ = tx.send(true).await;
                    return;
                }
                Err(_) => executor.timer(PAUSE).await,
            }
        }
        let _ = tx.send(false).await;
    })
    .detach();
}

#[cfg(not(any(target_os = "macos", windows)))]
fn clear_store(tx: async_channel::Sender<bool>, _: &mut App) {
    let _ = tx.try_send(true);
}
