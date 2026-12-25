//! Reads `config.json` of MLX models, and knows which files such a model consists of.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::gguf;

/// The format allows no larger header.
const MAX_WEIGHTS_HEADER_BYTES: u64 = 100_000_000;

/// Real files have less than 100 KB.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum JsonError {
    #[error("cannot read the file: {0}")]
    Io(#[from] io::Error),
    #[error("the file is larger than 16 MB")]
    TooLarge,
    #[error("the content is damaged: {0}")]
    Damaged(#[from] serde_json::Error),
}

pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, JsonError> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err(JsonError::TooLarge);
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the file is cut off: {expected} bytes expected, {actual} found")]
pub(crate) struct CutOff {
    pub expected: u64,
    pub actual: u64,
}

/// Whether a safetensors file ends before its data does. Only reads its header: 8 bytes with the
/// length of a JSON object, then this object, which names the place of every tensor behind it.
///
/// `None` also stands for a header that nobody understands. LM Studio may know more about it, and a
/// model that works must not look broken.
pub(crate) fn cut_off(path: &Path) -> io::Result<Option<CutOff>> {
    #[derive(serde::Deserialize)]
    struct Tensor {
        /// Start and end. The entry with the metadata has none.
        data_offsets: Option<(u64, u64)>,
    }

    let mut file = File::open(path)?;
    let actual = file.metadata()?.len();
    let ends_before = |expected| (actual < expected).then_some(CutOff { expected, actual });
    if let Some(cut_off) = ends_before(8) {
        return Ok(Some(cut_off));
    }
    let mut length = [0; 8];
    file.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    if length > MAX_WEIGHTS_HEADER_BYTES {
        return Ok(None);
    }
    let data_start = 8 + length;
    if let Some(cut_off) = ends_before(data_start) {
        return Ok(Some(cut_off));
    }
    let mut header = Vec::new();
    file.take(length).read_to_end(&mut header)?;
    let Ok(tensors) = serde_json::from_slice::<HashMap<String, Tensor>>(&header) else {
        return Ok(None);
    };
    let ends = tensors.values().filter_map(|tensor| tensor.data_offsets);
    let data_bytes = ends.map(|(_, end)| end).max().unwrap_or_default();
    Ok(ends_before(data_start.saturating_add(data_bytes)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlxConfig {
    pub architecture: Option<String>,
    pub quantization: Option<String>,
    pub max_context: Option<u64>,
    pub layout: MlxLayout,
}

/// What config.json says about the layers, for the size of the context cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MlxLayout {
    pub layers: Option<u64>,
    pub hidden_size: Option<u64>,
    pub heads: Option<u64>,
    pub kv_heads: Option<u64>,
    pub head_length: Option<u64>,
    /// Gemma 4 uses other values in the layers with full attention.
    pub global_kv_heads: Option<u64>,
    pub global_head_length: Option<u64>,
    pub sliding_window: Option<u64>,
    /// One entry per layer. Older models have no such list.
    pub layer_types: Option<Vec<LayerType>>,
    /// DeepSeek and others compress the cache in a way that the usual values do not describe.
    pub compressed_cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerType {
    Full,
    Sliding,
    /// Has a small state of fixed size instead of a cache that grows with the context.
    Linear,
    Other,
}

impl LayerType {
    fn from_name(name: &str) -> Self {
        match name {
            "full_attention" => Self::Full,
            "sliding_attention" => Self::Sliding,
            "linear_attention" => Self::Linear,
            _ => Self::Other,
        }
    }
}

impl MlxConfig {
    pub fn read(path: &Path) -> Result<Self, JsonError> {
        Ok(Self::from_json(&read_json(path)?))
    }

    /// The same for a file that is not on the disk.
    pub(crate) fn parse(content: &[u8]) -> Result<Self, JsonError> {
        Ok(Self::from_json(&serde_json::from_slice(content)?))
    }

    fn from_json(config: &Map<String, Value>) -> Self {
        // Models that also read images keep the values of the language model in `text_config`.
        let text = config.get("text_config").and_then(Value::as_object);
        let find = |key: &str| text.and_then(|text| text.get(key)).or(config.get(key));
        let number = |key: &str| find(key)?.as_u64();

        Self {
            architecture: config
                .get("model_type")
                .and_then(Value::as_str)
                .map(str::to_owned),
            quantization: ["quantization", "quantization_config"]
                .iter()
                .find_map(|key| quantization(config.get(*key)?))
                .or_else(|| {
                    ["dtype", "torch_dtype"]
                        .iter()
                        .find_map(|key| unquantized(find(key)?.as_str()?))
                        .map(str::to_owned)
                }),
            max_context: ["max_position_embeddings", "model_max_length"]
                .iter()
                .find_map(|key| number(key)),
            layout: MlxLayout {
                layers: number("num_hidden_layers"),
                hidden_size: number("hidden_size"),
                heads: number("num_attention_heads"),
                kv_heads: number("num_key_value_heads"),
                head_length: number("head_dim"),
                global_kv_heads: number("num_global_key_value_heads"),
                global_head_length: number("global_head_dim"),
                sliding_window: number("sliding_window"),
                layer_types: find("layer_types").and_then(|types| {
                    let names = types.as_array()?.iter().map(Value::as_str);
                    names.map(|name| name.map(LayerType::from_name)).collect()
                }),
                compressed_cache: number("kv_lora_rank").is_some(),
            },
        }
    }
}

/// `4bit` like LM Studio, or the name of a special number format such as `MXFP4`.
fn quantization(settings: &Value) -> Option<String> {
    let mode = settings.get("mode").and_then(Value::as_str);
    let bits = settings.get("bits").and_then(Value::as_u64);
    match mode {
        Some(mode) if mode != "affine" => Some(mode.to_ascii_uppercase()),
        _ => bits.map(|bits| format!("{bits}bit")),
    }
}

fn unquantized(number_type: &str) -> Option<&'static str> {
    match number_type {
        "bfloat16" => Some("BF16"),
        "float16" => Some("F16"),
        "float32" => Some("F32"),
        _ => None,
    }
}

/// Only for models without a usable config: `Qwen3.8-27B-MLX-4bit` gives `4bit`.
pub(crate) fn quantization_from_name(folder: &str) -> Option<String> {
    let is_bits = |word: &&str| {
        let digits = word.strip_suffix("bit").unwrap_or_default();
        (1..=2).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    let name = folder.to_ascii_lowercase();
    match name.split('-').rfind(is_bits) {
        Some(bits) => Some(bits.to_owned()),
        None => gguf::split_quantization(folder).1,
    }
}

/// Whether these file names of one folder contain a complete tokenizer.
/// `tokenizer_config.json` alone is not enough, it only has settings.
pub(crate) fn has_tokenizer<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let (mut vocabulary, mut merges) = (false, false);
    for name in names {
        match name {
            "tokenizer.json" | "tekken.json" => return true,
            name if is_tokenizer_data(name) => return true,
            "vocab.json" => vocabulary = true,
            "merges.txt" => merges = true,
            _ => {}
        }
    }
    vocabulary && merges
}

/// Tokenizer files that are not recognizable as text by their ending.
pub(crate) fn is_tokenizer_data(name: &str) -> bool {
    ["tokenizer.model", "spiece.model", "sentencepiece.bpe.model"].contains(&name)
        || name.ends_with(".tiktoken")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A safetensors file with two tensors
    pub(crate) fn weights(data_bytes: usize) -> Vec<u8> {
        let header = format!(
            r#"{{"__metadata__": {{"format": "mlx"}},
            "b": {{"dtype": "U8", "shape": [{data_bytes}], "data_offsets": [0, {data_bytes}]}},
            "a": {{"dtype": "U8", "shape": [0], "data_offsets": [0, 0]}}}}"#
        );
        let mut file = (header.len() as u64).to_le_bytes().to_vec();
        file.extend(header.as_bytes());
        file.resize(file.len() + data_bytes, 7);
        file
    }

    #[test]
    fn weights_that_are_cut_off() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("model.safetensors");
        let check = |content: &[u8]| {
            std::fs::write(&path, content).unwrap();
            cut_off(&path).unwrap()
        };
        let whole = weights(100);
        assert_eq!(check(&whole), None);
        for length in 0..whole.len() {
            let found = check(&whole[..length]).unwrap();
            assert_eq!(found.actual, length as u64);
            assert!(found.expected > found.actual && found.expected <= whole.len() as u64);
        }
        // Whatever comes behind the data is no problem.
        assert_eq!(check(&[&whole[..], b"more"].concat()), None);
        // Headers that nobody understands: zeros, a length without end, no JSON, other fields
        assert_eq!(check(&[0; 100]), None);
        assert_eq!(check(&[255; 100]), None);
        assert_eq!(check(b"\x02\0\0\0\0\0\0\0{["), None);
        assert_eq!(check(b"\x07\0\0\0\0\0\0\0{\"a\":1}"), None);
        assert_eq!(check(b"\x02\0\0\0\0\0\0\0{}"), None);
        // The largest number that fits
        let header = br#"{"a":{"data_offsets":[0,18446744073709551615]}}"#;
        let mut file = (header.len() as u64).to_le_bytes().to_vec();
        file.extend(header);
        assert_eq!(check(&file).unwrap().expected, u64::MAX);
    }

    fn read(content: &str) -> Result<MlxConfig, JsonError> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, content).unwrap();
        MlxConfig::read(&path)
    }

    fn config(architecture: &str, quantization: &str, max_context: u64) -> MlxConfig {
        MlxConfig {
            architecture: Some(architecture.into()),
            quantization: Some(quantization.into()),
            max_context: Some(max_context),
            layout: MlxLayout::default(),
        }
    }

    #[test]
    fn values_at_the_top_or_in_text_config() {
        let flat = r#"{"model_type": "gpt_oss", "max_position_embeddings": 131072,
            "quantization": {"group_size": 32, "bits": 4, "mode": "mxfp4", "model.x": {"bits": 8}}}"#;
        assert_eq!(read(flat).unwrap(), config("gpt_oss", "MXFP4", 131_072));

        let nested = r#"{"model_type": "gemma4", "quantization": {"bits": 4, "mode": "affine"},
            "text_config": {"model_type": "gemma4_text", "max_position_embeddings": 262144}}"#;
        assert_eq!(read(nested).unwrap(), config("gemma4", "4bit", 262_144));

        let other_names = r#"{"model_type": "a", "quantization_config": {"bits": 8},
            "text_config": {"model_max_length": 1048576}}"#;
        assert_eq!(read(other_names).unwrap(), config("a", "8bit", 1_048_576));

        let unquantized =
            r#"{"model_type": "a", "torch_dtype": "bfloat16", "model_max_length": 8}"#;
        assert_eq!(read(unquantized).unwrap(), config("a", "BF16", 8));
    }

    #[test]
    fn strange_values_are_unknown_and_damage_is_an_error() {
        let empty = MlxConfig {
            architecture: None,
            quantization: None,
            max_context: None,
            layout: MlxLayout::default(),
        };
        assert_eq!(read("{}").unwrap(), empty);
        let strange = r#"{"model_type": 1, "quantization": [], "text_config": "x",
            "max_position_embeddings": -5, "dtype": null, "sliding_window": null,
            "num_hidden_layers": "24", "layer_types": ["full_attention", 1]}"#;
        assert_eq!(read(strange).unwrap(), empty);

        let deep = "[".repeat(100_000);
        for damaged in ["", "[]", "{\"a\": ", "\"text\"", deep.as_str()] {
            assert!(matches!(read(damaged), Err(JsonError::Damaged(_))));
        }
    }

    #[test]
    fn layout_of_the_layers() {
        let config = r#"{"model_type": "gemma4", "num_hidden_layers": 9, "text_config": {
            "num_hidden_layers": 4, "hidden_size": 2816, "num_attention_heads": 16,
            "num_key_value_heads": 8, "head_dim": 256, "num_global_key_value_heads": 2,
            "global_head_dim": 512, "sliding_window": 1024, "layer_types": ["sliding_attention",
            "full_attention", "linear_attention", "new_attention"]}}"#;
        let expected = MlxLayout {
            layers: Some(4),
            hidden_size: Some(2816),
            heads: Some(16),
            kv_heads: Some(8),
            head_length: Some(256),
            global_kv_heads: Some(2),
            global_head_length: Some(512),
            sliding_window: Some(1024),
            layer_types: Some(vec![
                LayerType::Sliding,
                LayerType::Full,
                LayerType::Linear,
                LayerType::Other,
            ]),
            compressed_cache: false,
        };
        assert_eq!(read(config).unwrap().layout, expected);
        let compressed = read(r#"{"kv_lora_rank": 512}"#).unwrap().layout;
        assert!(compressed.compressed_cache);
    }

    #[test]
    fn quantization_from_folder_names() {
        for (folder, expected) in [
            ("Qwen3.8-27B-MLX-4bit", Some("4bit")),
            ("Model-MLX-8Bit", Some("8bit")),
            ("gpt-oss-20b-MXFP4", Some("MXFP4")),
            ("gpt-oss-20b", None),
            ("rabbit", None),
        ] {
            assert_eq!(quantization_from_name(folder).as_deref(), expected);
        }
    }

    #[test]
    fn tokenizers() {
        let has = |names: &[&str]| has_tokenizer(names.iter().copied());
        assert!(has(&["config.json", "tokenizer.json"]));
        assert!(has(&["tokenizer.model"]));
        assert!(has(&["merges.txt", "vocab.json"]));
        assert!(!has(&["vocab.json", "tokenizer_config.json"]));
        assert!(!has(&[]));
    }
}
