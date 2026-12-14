use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokenizers::decoders::DecoderWrapper;
use tokenizers::normalizers::NormalizerWrapper;
use tokenizers::pre_tokenizers::PreTokenizerWrapper;
use tokenizers::processors::PostProcessorWrapper;
use tokenizers::tokenizer::TokenizerImpl;

use crate::manifest::{AssetId, MANIFEST};
use crate::pool::{DIMENSIONS, mean_pool, normalized};
use crate::recipe::{Passage, RECIPE, RecipeError, SourcePart, Specials, chunk, query_input};
use crate::unigram::CompactUnigram;

pub type Tokenizer = TokenizerImpl<
    CompactUnigram,
    NormalizerWrapper,
    PreTokenizerWrapper,
    PostProcessorWrapper,
    DecoderWrapper,
>;

pub fn load_tokenizer(path: &Path) -> Result<Tokenizer, Failure> {
    let raw = std::fs::read_to_string(path).map_err(|_| Failure::Assets)?;
    serde_json::from_str(&raw).map_err(|_| Failure::Assets)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    #[error("model assets are missing or altered")]
    Assets,
    #[error("the model did not fit in memory")]
    Memory,
    #[error("the inference runtime is unavailable")]
    Runtime,
    #[error("too many passages")]
    TooMany,
    #[error("input over the token limit")]
    TooLong,
    #[error("the model produced an invalid vector")]
    Invalid,
}

impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::Memory => "memory",
            Self::Runtime => "runtime",
            Self::TooMany => "tooMany",
            Self::TooLong => "tooLong",
            Self::Invalid => "invalid",
        }
    }

    pub fn marks_device(self) -> bool {
        matches!(self, Self::Memory | Self::Runtime)
    }
}

impl From<RecipeError> for Failure {
    fn from(e: RecipeError) -> Self {
        match e {
            RecipeError::TooMany => Self::TooMany,
            RecipeError::TooLong => Self::TooLong,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct EmbedInput {
    pub subject: Option<String>,
    pub parts: Vec<SourcePart>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Embedded {
    pub passage: Passage,
    pub vector: [f32; DIMENSIONS],
}

#[derive(Debug, Clone)]
pub struct Runtime {
    pub library: Option<PathBuf>,
    pub threads: usize,
}

static ENVIRONMENT: OnceLock<Result<Environment, Failure>> = OnceLock::new();

fn environment(runtime: &Runtime) -> Result<&'static Environment, Failure> {
    ENVIRONMENT
        .get_or_init(|| {
            #[cfg(feature = "dynamic")]
            let builder = match &runtime.library {
                Some(path) => ort::init_from(path).map_err(|_| Failure::Runtime)?,
                None => return Err(Failure::Runtime),
            };
            #[cfg(not(feature = "dynamic"))]
            let builder = {
                let _ = runtime;
                ort::init()
            };
            builder
                .with_name("thelemail-embed")
                .build()
                .map_err(|_| Failure::Runtime)
        })
        .as_ref()
        .map_err(|e| *e)
}

pub fn asset_path(dir: &Path, id: AssetId) -> PathBuf {
    dir.join(MANIFEST.asset(id).file_name())
}

pub fn verify_asset(path: &Path, id: AssetId) -> Result<(), Failure> {
    let asset = MANIFEST.asset(id);
    let file = File::open(path).map_err(|_| Failure::Assets)?;
    if file.metadata().map_err(|_| Failure::Assets)?.len() != asset.size {
        return Err(Failure::Assets);
    }
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf).map_err(|_| Failure::Assets)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    if hex::encode(hash.finalize()) != asset.sha256 {
        return Err(Failure::Assets);
    }
    Ok(())
}

pub fn verify_assets(dir: &Path) -> Result<(), Failure> {
    for id in [AssetId::TokenizerConfig, AssetId::Tokenizer, AssetId::Model] {
        verify_asset(&asset_path(dir, id), id)?;
    }
    Ok(())
}

pub struct Model {
    tokenizer: Tokenizer,
    session: Session,
    specials: Specials,
    query_prefix: Vec<u32>,
    token_types: bool,
}

impl Model {
    pub fn load(runtime: &Runtime, dir: &Path) -> Result<Self, Failure> {
        verify_assets(dir)?;
        let env = environment(runtime)?;
        let tokenizer = load_tokenizer(&asset_path(dir, AssetId::Tokenizer))?;
        let session = Session::builder(env)
            .and_then(|b| {
                b.with_optimization_level(GraphOptimizationLevel::Disable)
                    .map_err(Into::into)
            })
            .and_then(|b| {
                b.with_intra_threads(runtime.threads.max(1))
                    .map_err(Into::into)
            })
            .and_then(|b| b.with_inter_threads(1).map_err(Into::into))
            .and_then(|mut b| b.commit_from_file(asset_path(dir, AssetId::Model)))
            .map_err(|_| Failure::Memory)?;
        let token_types = session
            .inputs()
            .iter()
            .any(|i| i.name() == "token_type_ids");
        let specials = {
            let ids = tokenizer
                .encode("", true)
                .map_err(|_| Failure::Invalid)?
                .get_ids()
                .to_vec();
            if ids.len() != 2 {
                return Err(Failure::Invalid);
            }
            Specials {
                cls: ids[0],
                sep: ids[1],
            }
        };
        let mut model = Self {
            tokenizer,
            session,
            specials,
            query_prefix: Vec::new(),
            token_types,
        };
        model.query_prefix = model.tokenize(RECIPE.query_prefix);
        Ok(model)
    }

    pub fn specials(&self) -> Specials {
        self.specials
    }

    pub fn tokenize(&self, text: &str) -> Vec<u32> {
        self.tokenizer
            .encode(text, false)
            .map(|e| e.get_ids().to_vec())
            .unwrap_or_default()
    }

    pub fn passages(
        &self,
        subject: Option<&str>,
        parts: &[SourcePart],
    ) -> Result<Vec<Passage>, Failure> {
        Ok(chunk(
            subject,
            parts,
            &mut |t| self.tokenize(t),
            self.specials,
        )?)
    }

    pub fn query_input(&self, text: &str) -> Result<Vec<u32>, Failure> {
        Ok(query_input(
            self.specials,
            &self.query_prefix,
            &self.tokenize(text),
        )?)
    }

    pub fn vector(&mut self, ids: &[u32]) -> Result<[f32; DIMENSIONS], Failure> {
        if ids.len() > RECIPE.total {
            return Err(Failure::TooLong);
        }
        let n = ids.len();
        let tensor = |values: Vec<i64>| {
            Tensor::from_array(([1usize, n], values)).map_err(|_| Failure::Memory)
        };
        let input_ids = tensor(ids.iter().map(|&i| i64::from(i)).collect())?;
        let mask = tensor(vec![1; n])?;
        let outputs = if self.token_types {
            let types = tensor(vec![0; n])?;
            self.session.run(ort::inputs!["input_ids" => input_ids, "attention_mask" => mask, "token_type_ids" => types])
        } else {
            self.session.run(ort::inputs!["input_ids" => input_ids, "attention_mask" => mask])
        }
        .map_err(|_| Failure::Memory)?;
        let hidden = outputs.get("last_hidden_state").ok_or(Failure::Invalid)?;
        let (_, data) = hidden
            .try_extract_tensor::<f32>()
            .map_err(|_| Failure::Invalid)?;
        let pooled = mean_pool(data, n).ok_or(Failure::Invalid)?;
        normalized(&pooled).ok_or(Failure::Invalid)
    }

    pub fn embed(
        &mut self,
        subject: Option<&str>,
        parts: &[SourcePart],
    ) -> Result<Vec<Embedded>, Failure> {
        let passages = self.passages(subject, parts)?;
        let mut out = Vec::with_capacity(passages.len());
        for passage in passages {
            let vector = self.vector(&passage.ids)?;
            out.push(Embedded { passage, vector });
        }
        Ok(out)
    }

    pub fn query(&mut self, text: &str) -> Result<[f32; DIMENSIONS], Failure> {
        let ids = self.query_input(text)?;
        self.vector(&ids)
    }
}
