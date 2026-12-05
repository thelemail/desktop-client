use gpui_kit::{App, QuitMode, application};
use thelemail_api::ApiConfig;
use thelemail_core::notify::{self, NotificationTarget};
use thelemail_core::webview_import;
use thelemail_core::{Core, CoreEvent};

use crate::bridge::{self, HubEvent};
use crate::gate;
use crate::instance::{self, Claim};
use crate::nav;
use crate::router::Route;
use crate::services::{self, Services};
use crate::window::{self, show_main};
use crate::{appearance, language, logging, menus, tray};

pub fn run() {
    let log = logging::init();
    let runtime = match services::runtime() {
        Ok(runtime) => runtime,
        Err(err) => {
            tracing::error!("boot: cannot start the core runtime: {err}");
            return;
        }
    };

    thelemail_core::updates::await_previous(std::env::args());
    let listener = match runtime.block_on(instance::claim()) {
        Ok(Claim::Running) => {
            tracing::info!("boot: already running, handed over");
            return;
        }
        Ok(Claim::First(listener)) => Some(listener),
        Err(err) => {
            tracing::warn!("boot: single instance unavailable: {err}");
            None
        }
    };

    #[cfg(windows)]
    notify::claim_app_id();

    let config = match ApiConfig::from_env() {
        Ok(config) => config,
        Err(err) => {
            tracing::error!("boot: invalid API configuration: {err}");
            return;
        }
    };
    let core = {
        let _enter = runtime.enter();
        match Core::new(config) {
            Ok(core) => core,
            Err(err) => {
                tracing::error!("boot: cannot build the network client: {err}");
                return;
            }
        }
    };
    let import_stage = webview_import::stage();

    let (show_tx, show_rx) = async_channel::unbounded::<()>();
    if let Some(listener) = listener {
        runtime.spawn(instance::serve(listener, show_tx));
    }

    let start = initial_route();
    #[cfg(target_os = "macos")]
    let universal = crate::universal_links::install();
    let app = application()
        .with_assets(thelemail_ui::icons::Assets)
        .with_quit_mode(QuitMode::Explicit);
    app.on_reopen(show_main);
    app.run(move |cx| {
        gpui_kit::init(cx);
        thelemail_ui::overlay::init(cx);
        thelemail_ui::editor::init(cx);
        crate::clipboard_html::init(cx);
        crate::spell::init(cx);
        thelemail_ui::fonts::register(cx);
        let handle = runtime.handle().clone();
        cx.set_global(Services::new(core.clone(), runtime, log));
        appearance::init(cx);
        language::init(cx);
        cx.on_app_quit(|cx| {
            Services::shutdown(cx);
            async {}
        })
        .detach();

        nav::init(start, cx);
        let hub = bridge::start(cx);
        gate::init(cx);
        crate::leave::init(cx);
        cx.subscribe(&hub, |_, event, cx| {
            if matches!(
                event,
                HubEvent::Core(CoreEvent::NotificationOpened(_)) | HubEvent::Missed(_)
            ) && let Some(target) = notify::take_opened()
            {
                open_notification(&target, cx);
            }
        })
        .detach();

        window::init(cx);
        menus::init(cx);
        tray::init(cx);
        crate::updater::init(cx);

        {
            let _enter = handle.enter();
            notify::prepare(&core);
        }

        cx.spawn(async move |cx| {
            while show_rx.recv().await.is_ok() {
                cx.update(show_main);
            }
        })
        .detach();
        #[cfg(target_os = "macos")]
        cx.spawn(async move |cx| {
            while let Ok(url) = universal.recv().await {
                cx.update(|cx| open_web_link(&url, cx));
            }
        })
        .detach();

        window::open_main(cx);
        crate::webview_import::begin(import_stage, cx);
        if let Some(target) = notify::take_opened() {
            open_notification(&target, cx);
        }
    });
}

fn open_notification(target: &NotificationTarget, cx: &mut App) {
    show_main(cx);
    gate::open_notification(target, cx);
}

#[cfg(target_os = "macos")]
fn open_web_link(url: &str, cx: &mut App) {
    show_main(cx);
    let origin = cx
        .global::<Services>()
        .core()
        .net()
        .config()
        .web_origin
        .clone();
    match thelemail_core::links::parse(url, &origin) {
        Some(link) => gate::open_link(Route::from(link), cx),
        None => tracing::warn!("boot: a universal link was not one the app opens"),
    }
}

fn initial_route() -> Route {
    #[cfg(debug_assertions)]
    {
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--route"
                && let Some(route) = args.next().as_deref().and_then(Route::parse)
            {
                return route;
            }
        }
    }
    Route::chooser()
}
