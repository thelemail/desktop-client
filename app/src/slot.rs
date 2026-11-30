use gpui_kit::App;
use thelemail_core::{mirror, realtime, session};
use tokio::task::JoinHandle;

use crate::services::Services;

pub struct SlotServices {
    account_id: String,
    fresh: JoinHandle<()>,
}

impl SlotServices {
    pub fn start(account_id: &str, cx: &App) -> Self {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime();
        let fresh = runtime.spawn(session::keep_fresh(core.clone(), account_id.to_string()));
        let id = account_id.to_string();
        runtime.spawn(async move {
            if let Err(err) = realtime::open(&core, &id) {
                tracing::warn!("slot: realtime did not open: {err}");
            }
            let opening = core.clone();
            let opened_id = id.clone();
            let opened =
                tokio::task::spawn_blocking(move || opening.mirror().open(&opened_id)).await;
            match opened {
                Ok(Ok(())) => {
                    if let Err(err) = mirror::start_sync(&core, &id) {
                        tracing::warn!("slot: mirror sync did not start: {err}");
                    }
                }
                Ok(Err(err)) => tracing::warn!("slot: mirror did not open: {err}"),
                Err(err) => tracing::warn!("slot: opening the mirror failed: {err}"),
            }
        });
        Self {
            account_id: account_id.to_string(),
            fresh,
        }
    }

    pub fn account_id(&self) -> &str {
        &self.account_id
    }

    pub fn stop(self, cx: &App) {
        self.fresh.abort();
        let core = cx.global::<Services>().core();
        core.realtime().close(&self.account_id);
        core.mirror().stop_watch(&self.account_id);
    }
}
