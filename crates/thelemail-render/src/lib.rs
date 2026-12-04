#![forbid(unsafe_code)]

mod allowlist;
mod css;
mod designed;
mod document;
mod dom;
mod fragment;
#[cfg(test)]
mod hostile_tests;
#[cfg(test)]
mod interop_tests;
#[cfg(any(test, feature = "fuzzing"))]
mod invariants;
mod js;
mod link;
mod mailto;
mod plain;
mod policy;
mod print;
mod quote;
mod quote_split;
mod sanitize;
mod signature;
mod text;
mod thread_fold;
mod tracking;

#[cfg(feature = "fuzzing")]
pub mod fuzzing {
    pub use crate::invariants::{check_body, check_css, check_signature};
}

pub use css::scrub_css;
pub use designed::looks_designed;
pub use document::{
    BodySource, CSP, RenderOptions, RenderedBody, Theme, base_style, build_src_doc, fit_zoom,
    render_body, render_body_with, with_theme,
};
pub use fragment::{Fragment, FragmentNode, sanitize_fragment};
pub use link::{LinkAction, link_action, link_preview};
pub use mailto::{Mailto, parse_mailto};
pub use plain::plain_to_html;
pub use policy::{Resource, opens_externally, resolve_resource};
pub use print::{PrintHeaders, PrintLabels, print_document};
pub use quote::{
    FORWARD_MARKER, QuoteSource, forward_quote_html, forward_quote_text, reply_attribution,
    reply_quote_html, reply_quote_text, snippet_source, stripped_subject,
};
pub use quote_split::{QuoteSplit, SplitKind, split_quoted_html, split_quoted_text};
pub use sanitize::{MAX_ELEMENT_DEPTH, SanitizeOptions, sanitize_html, sanitize_signature_html};
pub use signature::{
    SIGNATURE_ATTR, SIGNATURE_IMAGE_ATTR, has_renderable_html, host_signature_images,
    place_signature_images, signature_image_keys, unhosted_image_sources,
    unwrap_signature_sentinel,
};
pub use text::{count_matches, is_designed_doc, visible_text};
pub use thelemail_mime::{InlinePart, InlineParts};
pub use thread_fold::{FoldEntry, FoldRow, focus_id_of, fold_rows, initial_open_ids};
pub use tracking::{TRACKING_PARAMS, strip_tracking_params};
