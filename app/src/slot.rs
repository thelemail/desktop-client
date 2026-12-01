use gpui_kit::App;
use thelemail_core::{collections, counts, mirror, realtime, scheduled, session};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::services::Services;

pub struct SlotServices {
    account_id: String,
    fresh: JoinHandle<()>,
    opened: watch::Receiver<Option<bool>>,
}

impl SlotServices {
    pub fn start(account_id: &str, cx: &App) -> Self {
        let services = cx.global::<Services>();
        let core = services.core().clone();
        let runtime = services.runtime();
        let fresh = runtime.spawn(session::keep_fresh(core.clone(), account_id.to_string()));
        let id = account_id.to_string();
        let (opened_tx, opened) = watch::channel(None);
        runtime.spawn(async move {
            if let Err(err) = realtime::open(&core, &id) {
                tracing::warn!("slot: realtime did not open: {err}");
            }
            let opening = core.clone();
            let opened_id = id.clone();
            let opened = tokio::task::spawn_blocking(move || {
                opening.mirror().open(&opened_id)?;
                let rows = counts::snapshot(&opening, &opened_id);
                counts::restore(&opening, &opened_id, &rows);
                scheduled::restore(&opening, &opened_id, &rows);
                collections::restore(&opening, &opened_id);
                Ok::<_, String>(())
            })
            .await;
            let open = match opened {
                Ok(Ok(())) => {
                    if let Err(err) = mirror::start_sync(&core, &id) {
                        tracing::warn!("slot: mirror sync did not start: {err}");
                    }
                    true
                }
                Ok(Err(err)) => {
                    tracing::warn!("slot: mirror did not open: {err}");
                    false
                }
                Err(err) => {
                    tracing::warn!("slot: opening the mirror failed: {err}");
                    false
                }
            };
            let _ = opened_tx.send(Some(open));
        });
        Self {
            account_id: account_id.to_string(),
            fresh,
            opened,
        }
    }

    pub fn mirror_opened(&self) -> watch::Receiver<Option<bool>> {
        self.opened.clone()
    }

    pub fn stop(self, cx: &App) {
        self.fresh.abort();
        let core = cx.global::<Services>().core();
        core.realtime().close(&self.account_id);
        core.mirror().stop_watch(&self.account_id);
    }
}
