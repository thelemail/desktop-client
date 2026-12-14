#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;

use crate::epoch::SEMANTIC_EPOCH;
use crate::manifest::MANIFEST;
use crate::model::{EmbedInput, Failure, Model, Runtime};
use crate::pool::{DIMENSIONS, encode_half};

pub const OK: i32 = 0;
pub const ASSETS: i32 = 1;
pub const MEMORY: i32 = 2;
pub const RUNTIME: i32 = 3;
pub const TOO_MANY: i32 = 4;
pub const TOO_LONG: i32 = 5;
pub const INVALID: i32 = 6;
pub const ARGUMENT: i32 = 7;
pub const PANIC: i32 = 8;

pub struct Handle {
    model: Mutex<Model>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WirePassage {
    field: u8,
    attachment_id: Option<String>,
    place: Option<String>,
    refs: Vec<[i64; 3]>,
    vector: String,
}

#[derive(Serialize)]
struct WireEmbedded {
    passages: Vec<WirePassage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAsset {
    file: String,
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WireAssets {
    hash: String,
    semantic_epoch: i64,
    total: u64,
    assets: Vec<WireAsset>,
}

fn code(f: Failure) -> i32 {
    match f {
        Failure::Assets => ASSETS,
        Failure::Memory => MEMORY,
        Failure::Runtime => RUNTIME,
        Failure::TooMany => TOO_MANY,
        Failure::TooLong => TOO_LONG,
        Failure::Invalid => INVALID,
    }
}

fn guarded(f: impl FnOnce() -> i32) -> i32 {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(PANIC)
}

unsafe fn text<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(p) }.to_str().ok()
}

unsafe fn bytes<'a>(p: *const u8, len: usize) -> Option<&'a [u8]> {
    if p.is_null() {
        return if len == 0 { Some(&[]) } else { None };
    }
    Some(unsafe { std::slice::from_raw_parts(p, len) })
}

unsafe fn hand_out(data: Vec<u8>, out: *mut *mut u8, out_len: *mut usize) -> i32 {
    if out.is_null() || out_len.is_null() {
        return ARGUMENT;
    }
    let boxed = data.into_boxed_slice();
    let len = boxed.len();
    let ptr = Box::into_raw(boxed).cast::<u8>();
    unsafe {
        *out = ptr;
        *out_len = len;
    }
    OK
}

unsafe fn handle<'a>(h: *mut Handle) -> Option<&'a Handle> {
    if h.is_null() {
        None
    } else {
        Some(unsafe { &*h })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_assets(out: *mut *mut u8, out_len: *mut usize) -> i32 {
    guarded(|| {
        let wire = WireAssets {
            hash: MANIFEST.hash.clone(),
            semantic_epoch: *SEMANTIC_EPOCH,
            total: MANIFEST.total(),
            assets: MANIFEST
                .assets
                .iter()
                .map(|a| WireAsset {
                    file: a.file_name(),
                    path: a.url_path(),
                    size: a.size,
                    sha256: a.sha256.clone(),
                })
                .collect(),
        };
        match serde_json::to_vec(&wire) {
            Ok(data) => unsafe { hand_out(data, out, out_len) },
            Err(_) => INVALID,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_open(
    dir: *const c_char,
    library: *const c_char,
    threads: u32,
    out: *mut *mut Handle,
) -> i32 {
    guarded(|| {
        let Some(dir) = (unsafe { text(dir) }) else {
            return ARGUMENT;
        };
        if out.is_null() {
            return ARGUMENT;
        }
        let runtime = Runtime {
            library: unsafe { text(library) }.map(PathBuf::from),
            threads: threads as usize,
        };
        match Model::load(&runtime, &PathBuf::from(dir)) {
            Ok(model) => {
                let h = Box::new(Handle {
                    model: Mutex::new(model),
                });
                unsafe { *out = Box::into_raw(h) };
                OK
            }
            Err(f) => code(f),
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_passages(
    h: *mut Handle,
    input: *const u8,
    len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    guarded(|| {
        let (Some(h), Some(input)) = (unsafe { handle(h) }, unsafe { bytes(input, len) }) else {
            return ARGUMENT;
        };
        let Ok(input) = serde_json::from_slice::<EmbedInput>(input) else {
            return ARGUMENT;
        };
        let Ok(mut model) = h.model.lock() else {
            return PANIC;
        };
        let embedded = match model.embed(input.subject.as_deref(), &input.parts) {
            Ok(e) => e,
            Err(f) => return code(f),
        };
        drop(model);
        let wire = WireEmbedded {
            passages: embedded
                .into_iter()
                .map(|e| WirePassage {
                    field: e.passage.field,
                    attachment_id: e.passage.attachment_id,
                    place: e.passage.place,
                    refs: e
                        .passage
                        .refs
                        .iter()
                        .map(|r| [r.part, r.start as i64, r.end as i64])
                        .collect(),
                    vector: STANDARD.encode(encode_half(&e.vector)),
                })
                .collect(),
        };
        match serde_json::to_vec(&wire) {
            Ok(data) => unsafe { hand_out(data, out, out_len) },
            Err(_) => INVALID,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_query(
    h: *mut Handle,
    query: *const u8,
    len: usize,
    out: *mut *mut u8,
    out_len: *mut usize,
) -> i32 {
    guarded(|| {
        let (Some(h), Some(query)) = (unsafe { handle(h) }, unsafe { bytes(query, len) }) else {
            return ARGUMENT;
        };
        let Ok(query) = std::str::from_utf8(query) else {
            return ARGUMENT;
        };
        let Ok(mut model) = h.model.lock() else {
            return PANIC;
        };
        let vector = match model.query(query) {
            Ok(v) => v,
            Err(f) => return code(f),
        };
        let mut data = Vec::with_capacity(DIMENSIONS * 4);
        for x in vector {
            data.extend_from_slice(&x.to_le_bytes());
        }
        unsafe { hand_out(data, out, out_len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_free(p: *mut u8, len: usize) {
    if p.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) });
    }));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn thelemail_embed_close(h: *mut Handle) {
    if h.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(unsafe { Box::from_raw(h) });
    }));
}
