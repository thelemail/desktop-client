#![forbid(unsafe_code)]

mod address;
mod body;
mod build;
mod extract;
pub mod ical;
mod import;
mod pgpmime;
mod postal_address;
mod postal_text;
mod words;

pub use address::{
    ParsedMailbox, inside_mailbox, is_email, parse_address_list, parse_mailbox,
    sanitize_display_name, split_address_list,
};
pub use body::{
    AttachmentPart, BodyError, BodyOptions, CalendarSource, InlinePart, InlineParts,
    MAX_CALENDAR_PARTS, MAX_EMBEDDED_MESSAGES, MAX_MIME_DEPTH, ParsedBody, parse_body,
};
pub use build::{
    BASE64_WINDOW, Boundaries, CalendarPart, Disposition, IssuedHeaders, MimeArgs, MimeAttachment,
    Party, RandomBoundaries, RelatedPart, base64_lines, build_body_entity, build_mime,
    compose_mime, encode_header_text, fold_header, message_id_domain, normalize_crlf,
    quoted_printable, utc_date,
};
pub use extract::{AttachmentMeta, DEFAULT_MAX_TEXT_BYTES, Extracted, extract};
pub use import::{
    ImportAttachment, ImportDisposition, ImportedEml, parse_import, remote_image_urls,
    replace_image_sources,
};
pub use pgpmime::{MAX_PGP_LAYERS, extract_pgp_armor, is_pgp_encrypted_mime};
pub use postal_address::{PostalAddress, parse_postal_addresses};
pub use postal_text::iso_date;
pub use words::decode_words;
