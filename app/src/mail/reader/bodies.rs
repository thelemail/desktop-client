use std::sync::Arc;

use gpui_kit::{App, ClipboardItem, Context, Pixels, Window, point};
use thelemail_render::{LinkAction, link_action, link_preview};
use thelemail_ui::theme::Theme;

use super::blitz_body::{self, BlitzBody};

use super::surface::{Surface, SurfaceKey};
use super::web_body::{self, WebSlot};
use super::{BodyState, Reader};
use crate::mail::ComposeMailto;
use crate::router::Route;
use crate::services::Services;

pub struct Mounted {
    pub origin: usize,
    pub surface: Surface,
}

impl Reader {
    pub(super) fn strip_tracking(&self, cx: &App) -> bool {
        self.settings(cx)
            .is_none_or(|s| s.privacy.strip_tracking_params)
    }

    pub(super) fn blitz(&mut self, key: &SurfaceKey) -> Option<&mut BlitzBody> {
        match self.open.as_mut()?.surfaces.get_mut(key) {
            Some(Mounted {
                surface: Surface::Blitz(view),
                ..
            }) => Some(view),
            _ => None,
        }
    }

    pub(super) fn web_slot(&mut self, key: &SurfaceKey) -> Option<&mut WebSlot> {
        match self.open.as_mut()?.surfaces.get_mut(key) {
            Some(Mounted {
                surface: Surface::Web(slot),
                ..
            }) => Some(slot),
            _ => None,
        }
    }

    pub(super) fn web_slots(&self) -> impl Iterator<Item = (&SurfaceKey, &WebSlot)> {
        self.open
            .iter()
            .flat_map(|open| open.surfaces.iter())
            .filter_map(|(key, mounted)| match &mounted.surface {
                Surface::Web(slot) => Some((key, slot)),
                Surface::Blitz(_) => None,
            })
    }

    pub(super) fn blitz_keys(&self) -> Vec<SurfaceKey> {
        self.open
            .iter()
            .flat_map(|open| open.surfaces.iter())
            .filter(|(_, mounted)| matches!(mounted.surface, Surface::Blitz(_)))
            .map(|(key, _)| key.clone())
            .collect()
    }

    pub(super) fn mount(&mut self, key: &SurfaceKey, theme: Theme) -> bool {
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        let Some(BodyState::Ready(body)) = open.bodies.get(&key.id) else {
            open.surfaces.remove(key);
            return false;
        };
        let rendered = body.rendered.clone();
        let origin = Arc::as_ptr(&rendered) as usize;
        if open
            .surfaces
            .get(key)
            .is_some_and(|mounted| mounted.origin == origin)
        {
            return true;
        }
        let src = if key.quoted {
            match rendered.quoted_src_doc.clone() {
                Some(src) => src,
                None => {
                    open.surfaces.remove(key);
                    return false;
                }
            }
        } else {
            rendered.src_doc.clone()
        };
        let designed = thelemail_render::is_designed_doc(&src);
        if let Some(mut old) = open.surfaces.remove(key) {
            self.retired.extend(old.surface.take_images());
        }
        let Some(open) = self.open.as_mut() else {
            return false;
        };
        open.surfaces.insert(
            key.clone(),
            Mounted {
                origin,
                surface: Surface::new(Arc::new(src), designed, theme),
            },
        );
        true
    }

    pub(super) fn unmount_hidden(&mut self) {
        if self.open.is_none() {
            return;
        }
        let wanted: Vec<SurfaceKey> = self
            .visible_bodies()
            .into_iter()
            .flat_map(|id| {
                let quoted = open_has_quoted(self, &id);
                let mut keys = vec![SurfaceKey::main(&id)];
                if quoted {
                    keys.push(SurfaceKey::quoted(&id));
                }
                keys
            })
            .collect();
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let gone: Vec<SurfaceKey> = open
            .surfaces
            .keys()
            .filter(|key| !wanted.contains(key))
            .cloned()
            .collect();
        for key in gone {
            if let Some(mut old) = open.surfaces.remove(&key) {
                self.retired.extend(old.surface.take_images());
            }
        }
    }

    pub(super) fn surface_sync(
        &mut self,
        key: &SurfaceKey,
        width: f32,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.blitz(key).is_some() {
            blitz_body::sync(self, key, width, theme, window, cx);
        } else if self.web_slot(key).is_some() {
            web_body::sync(self, key, theme, window, cx);
        }
    }

    pub(super) fn surface_ready(&mut self, key: &SurfaceKey) -> Option<bool> {
        if let Some(view) = self.blitz(key) {
            return Some(view.ready() || view.failed());
        }
        self.web_slot(key).map(|slot| slot.ready())
    }

    pub(super) fn drop_retired(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for image in std::mem::take(&mut self.retired) {
            cx.drop_image(image, Some(window));
        }
    }

    pub(super) fn bodies_settled(&self) -> bool {
        let Some(open) = &self.open else {
            return true;
        };
        self.visible_bodies().iter().all(|id| {
            matches!(
                open.bodies.get(id),
                Some(BodyState::Ready(_) | BodyState::Failed(_))
            )
        })
    }

    pub(super) fn follow_link(&mut self, href: &str, cx: &mut Context<Self>) {
        let action = link_action(href, self.strip_tracking(cx));
        let origin = cx
            .global::<Services>()
            .core()
            .net()
            .config()
            .web_origin
            .clone();
        let inside = match &action {
            LinkAction::Open(url) => thelemail_core::links::parse(url.as_str(), &origin),
            _ => None,
        };
        tracing::debug!(
            "reader: link {}",
            match &action {
                LinkAction::Open(_) if inside.is_some() => "opens in the app",
                LinkAction::Open(_) => "opens externally",
                LinkAction::Compose(_) => "composes",
                LinkAction::Refuse => "refused",
            }
        );
        if let Some(link) = inside {
            crate::gate::open_link(Route::from(link), cx);
            return;
        }
        match action {
            LinkAction::Open(url) => {
                if let Err(err) = thelemail_core::shell::open_external(url.as_str()) {
                    tracing::warn!("reader: a link did not open: {err}");
                }
            }
            LinkAction::Compose(mailto) => {
                cx.dispatch_action(&ComposeMailto { mailto, from: None })
            }
            LinkAction::Refuse => {}
        }
    }

    pub(super) fn hover_changed(&mut self, cx: &mut Context<Self>) {
        let keys = self.blitz_keys();
        let blitz = keys
            .iter()
            .find_map(|key| self.blitz(key).and_then(|view| view.hover.clone()));
        let next = blitz.or_else(|| self.web_hover.clone());
        let strip = self.strip_tracking(cx);
        let shown = next.as_deref().and_then(|href| link_preview(href, strip));
        if shown != self.link_pill {
            self.link_pill = shown;
            cx.notify();
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn set_web_hover(&mut self, href: Option<String>, cx: &mut Context<Self>) {
        if self.web_hover != href {
            self.web_hover = href;
            self.hover_changed(cx);
        }
    }

    pub(super) fn clear_other_selections(&mut self, keep: &SurfaceKey, cx: &mut Context<Self>) {
        for key in self.blitz_keys() {
            if &key == keep {
                continue;
            }
            let Some(view) = self.blitz(&key) else {
                continue;
            };
            if !view.selected {
                continue;
            }
            view.selected = false;
            view.repaint();
            if let Some(body) = view.body().cloned() {
                cx.spawn(async move |_, _| {
                    let _ = body.select(thelemail_body::SelectOp::Clear).await;
                })
                .detach();
            }
        }
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let keys = self.blitz_keys();
        let Some(body) = keys.iter().find_map(|key| {
            self.blitz(key)
                .filter(|view| view.selected)
                .and_then(|view| view.body().cloned())
        }) else {
            return false;
        };
        cx.spawn(async move |_, cx| {
            if let Some(text) = body.selected_text().await {
                cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
            }
        })
        .detach();
        true
    }

    #[cfg(target_os = "macos")]
    pub(super) fn scroll_by(&mut self, dy: f32, _: &mut Window, cx: &mut Context<Self>) {
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        let y = (f32::from(offset.y) + dy).clamp(-f32::from(max.y), 0.0);
        self.scroll.set_offset(point(offset.x, gpui_kit::px(y)));
        cx.notify();
    }

    pub(super) fn scroll_into_view(&mut self, top: Pixels, height: f32, cx: &mut Context<Self>) {
        let viewport = self.scroll.bounds();
        let margin = 48.0;
        let top_rel = f32::from(top - viewport.origin.y);
        let view_h = f32::from(viewport.size.height);
        let dy = if top_rel < margin {
            margin - top_rel
        } else if top_rel + height > view_h - margin {
            (view_h - margin) - (top_rel + height)
        } else {
            return;
        };
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        let y = (f32::from(offset.y) + dy).clamp(-f32::from(max.y), 0.0);
        self.scroll.set_offset(point(offset.x, gpui_kit::px(y)));
        cx.notify();
    }
}

fn open_has_quoted(reader: &Reader, id: &str) -> bool {
    reader.open.as_ref().is_some_and(|open| {
        open.quoted.contains(id)
            && matches!(open.bodies.get(id), Some(BodyState::Ready(body)) if body.rendered.quoted_src_doc.is_some())
    })
}
