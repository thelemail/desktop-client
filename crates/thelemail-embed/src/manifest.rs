use std::sync::LazyLock;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::json::canonical;

pub const MANIFEST_JSON: &str = include_str!("model-manifest.json");
pub const ASSET_PATH: &str = "/_app/immutable/models/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetId {
    Model,
    Tokenizer,
    TokenizerConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub id: AssetId,
    pub size: u64,
    pub sha256: String,
    pub ext: &'static str,
}

impl Asset {
    pub fn file_name(&self) -> String {
        format!("{}{}", self.sha256, self.ext)
    }

    pub fn url_path(&self) -> String {
        format!("{ASSET_PATH}{}", self.file_name())
    }
}

#[derive(Debug)]
pub struct Manifest {
    pub hash: String,
    pub assets: Vec<Asset>,
}

impl Manifest {
    pub fn total(&self) -> u64 {
        self.assets.iter().map(|a| a.size).sum()
    }

    pub fn asset(&self, id: AssetId) -> &Asset {
        self.assets
            .iter()
            .find(|a| a.id == id)
            .expect("pinned manifest lists every asset")
    }

    pub fn model_id(&self) -> i64 {
        i64::from_str_radix(&self.hash[..12], 16).expect("manifest hash is hex")
    }
}

#[derive(Deserialize)]
struct File {
    id: String,
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Pinned {
    files: Vec<File>,
}

fn load() -> Manifest {
    let value: serde_json::Value =
        serde_json::from_str(MANIFEST_JSON).expect("pinned manifest is JSON");
    let hash = hex::encode(Sha256::digest(canonical(&value).as_bytes()));
    let pinned: Pinned = serde_json::from_value(value).expect("pinned manifest has files");
    let assets = pinned
        .files
        .into_iter()
        .filter_map(|f| {
            let id = match f.id.as_str() {
                "model" => AssetId::Model,
                "tokenizer" => AssetId::Tokenizer,
                "tokenizerConfig" => AssetId::TokenizerConfig,
                _ => return None,
            };
            let ext = if f.path.ends_with(".onnx") {
                ".onnx"
            } else {
                ".json"
            };
            Some(Asset {
                id,
                size: f.size,
                sha256: f.sha256,
                ext,
            })
        })
        .collect();
    Manifest { hash, assets }
}

pub static MANIFEST: LazyLock<Manifest> = LazyLock::new(load);
