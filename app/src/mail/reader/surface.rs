use std::sync::Arc;

use gpui_kit::SharedString;
use thelemail_ui::theme::{Appearance, Theme};

use super::blitz_body::BlitzBody;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SurfaceKey {
    pub id: String,
    pub quoted: bool,
}

impl SurfaceKey {
    pub fn main(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            quoted: false,
        }
    }

    pub fn quoted(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            quoted: true,
        }
    }

    pub fn element_name(&self) -> SharedString {
        if self.quoted {
            format!("{}-quoted", self.id).into()
        } else {
            self.id.clone().into()
        }
    }
}

pub fn doc_theme(theme: Theme) -> thelemail_render::Theme {
    match theme.appearance {
        Appearance::Light => thelemail_render::Theme::Light,
        Appearance::Dark => thelemail_render::Theme::Dark,
    }
}

pub enum Surface {
    Blitz(Box<BlitzBody>),
    Web(super::web_body::WebSlot),
}

impl Surface {
    pub fn take_images(&mut self) -> Vec<Arc<gpui_kit::RenderImage>> {
        match self {
            Surface::Blitz(view) => view.take_images(),
            Surface::Web(slot) => slot.take_images(),
        }
    }

    pub fn new(src: Arc<String>, designed: bool, theme: Theme) -> Self {
        if designed {
            Surface::Web(super::web_body::WebSlot::new(src))
        } else {
            Surface::Blitz(Box::new(BlitzBody::new(src, doc_theme(theme))))
        }
    }
}
