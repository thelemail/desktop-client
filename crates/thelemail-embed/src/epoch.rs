use std::sync::LazyLock;

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::json::canonical;
use crate::manifest::MANIFEST;
use crate::pool::DIMENSIONS;
use crate::recipe::RECIPE;

pub const DOCUMENT_EPOCH: i64 = 1001;

pub fn epoch_input(manifest_hash: &str, document_epoch: i64) -> String {
    canonical(&json!({
        "recipe": {
            "version": RECIPE.version,
            "prefix": RECIPE.prefix,
            "queryPrefix": RECIPE.query_prefix,
            "context": RECIPE.context,
            "content": RECIPE.content,
            "overlap": RECIPE.overlap,
            "total": RECIPE.total,
            "maxPassages": RECIPE.max_passages,
            "fields": RECIPE.fields,
        },
        "vector": { "storage": "fp16-le", "dimensions": DIMENSIONS, "pooling": "attention-mean", "normalization": "l2" },
        "documentEpoch": document_epoch,
        "manifest": manifest_hash,
    }))
}

pub fn semantic_epoch_of(manifest_hash: &str, document_epoch: i64) -> i64 {
    let digest = Sha256::digest(epoch_input(manifest_hash, document_epoch).as_bytes());
    digest[..6]
        .iter()
        .fold(0i64, |n, b| (n << 8) | i64::from(*b))
}

pub static SEMANTIC_EPOCH: LazyLock<i64> =
    LazyLock::new(|| semantic_epoch_of(&MANIFEST.hash, DOCUMENT_EPOCH));
