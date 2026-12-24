//! Reads the header of GGUF model files (versions 2 and 3), from the disk or while it is loaded.
//!
//! Model files come from the internet, so nothing in them is trusted: every length is checked
//! against the size of the file before it is used, and there are fixed limits for everything that
//! is kept in memory or repeated. A broken file gives a [`GgufError`], never a panic.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Read};
use std::ops::Range;
use std::path::Path;

use serde::Serialize;

/// Real headers have about 16 MB (tokenizer lists) and 70 keys. The limits leave a lot of room
/// and still keep the time and memory for a malicious file small.
const MAX_HEADER_BYTES: u64 = 256 * 1024 * 1024;
const MAX_KEYS: u64 = 4096;
const MAX_KEY_BYTES: u64 = 1024;
const MAX_TENSORS: u64 = 262_144;
const MAX_DIMENSIONS: u32 = 8;
const MAX_NESTED_ARRAYS: u32 = 4;
/// Longer texts and number lists are skipped like any other value this module does not need.
const MAX_TEXT_BYTES: u64 = 4096;
const MAX_KEPT_NUMBERS: u64 = 4096;

const DEFAULT_ALIGNMENT: u64 = 32;
const LOOKUP_TABLE: &str = "per_layer_token_embd";

#[derive(Debug, thiserror::Error)]
pub enum GgufError {
    #[error("cannot read the file: {0}")]
    Io(#[from] io::Error),
    #[error("not a GGUF file")]
    WrongMagic,
    #[error("GGUF version {0} is not supported")]
    UnsupportedVersion(u32),
    #[error("the file ends in the middle of the header")]
    HeaderCutOff,
    #[error("the file is cut off: {expected} bytes expected, {actual} found")]
    DataCutOff { expected: u64, actual: u64 },
    #[error("the header is damaged: {0}")]
    Damaged(&'static str),
    #[error("the header is larger than expected: {0}")]
    TooLarge(&'static str),
    /// Not an error of a single file: only the first file of a split model has one.
    #[error("the header does not name an architecture")]
    NoArchitecture,
}

/// A value that is either the same for all layers or listed for each layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum PerLayer {
    Same(u64),
    Each(Vec<u64>),
}

/// What is needed to estimate the size of the context cache.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Attention {
    pub embedding_length: Option<u64>,
    pub head_count: Option<u64>,
    pub head_count_kv: Option<PerLayer>,
    pub key_length: Option<u64>,
    pub value_length: Option<u64>,
    /// Every n-th layer uses full attention, the others need no growing cache.
    pub full_attention_interval: Option<u64>,
    /// Some layers only look back this many tokens.
    pub sliding_window: Option<u64>,
    /// For each layer whether it is one of them
    pub sliding_window_pattern: Option<Vec<bool>>,
    /// Key and value length of these layers, if they differ from the others
    pub key_length_swa: Option<u64>,
    pub value_length_swa: Option<u64>,
}

/// One file of a model that consists of several files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Split {
    /// Starts at 0, unlike the number in the file name.
    pub index: Option<u64>,
    pub count: u64,
    /// Tensors in all files together
    pub tensor_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GgufInfo {
    pub version: u32,
    /// Missing in all files of a split model except the first one.
    pub architecture: Option<String>,
    pub name: Option<String>,
    /// `general.type`: `model`, `mmproj`, `adapter`, `imatrix` and so on
    pub kind: Option<String>,
    pub size_label: Option<String>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub block_count: Option<u64>,
    pub attention: Attention,
    pub expert_count: Option<u64>,
    pub split: Option<Split>,
    /// Tensors in this file
    pub tensor_count: u64,
    /// Blocks with tensors in this file. A draft model can claim to have all blocks of the main
    /// model in `block_count` and contain only one.
    pub blocks_in_file: u64,
    /// Size of a lookup table that llama.cpp can leave on the SSD.
    pub per_layer_token_embd_bytes: Option<u64>,
}

/// Where a header comes from
pub(crate) trait Source: Read + Sized {
    fn skip(&mut self, bytes: u64) -> io::Result<()> {
        let skipped = io::copy(&mut self.take(bytes), &mut io::sink())?;
        if skipped == bytes {
            Ok(())
        } else {
            Err(ErrorKind::UnexpectedEof.into())
        }
    }
}

impl Source for BufReader<File> {
    fn skip(&mut self, bytes: u64) -> io::Result<()> {
        // No file is that long.
        let distance = i64::try_from(bytes).map_err(|_| ErrorKind::UnexpectedEof)?;
        self.seek_relative(distance)
    }
}

impl GgufInfo {
    /// Opens the file read-only and reads its header. The model data itself is not read.
    pub fn read(path: &Path) -> Result<Self, GgufError> {
        let file = File::open(path)?;
        let file_bytes = file.metadata()?.len();
        let source = BufReader::with_capacity(256 * 1024, file);
        Self::read_from(source, file_bytes, path)
    }

    /// Reads nothing behind the header. `file_bytes` is the size of the whole file, and `path` is
    /// only needed for its name.
    pub(crate) fn read_from(
        source: impl Source,
        file_bytes: u64,
        path: &Path,
    ) -> Result<Self, GgufError> {
        let mut reader = Reader {
            inner: source,
            position: 0,
            file_bytes,
        };

        if reader.bytes::<4>().map_err(no_magic)? != *b"GGUF" {
            return Err(GgufError::WrongMagic);
        }
        let version = reader.u32()?;
        // Version 1 has shorter lengths and is long gone. Big-endian files also end up here.
        if !(2..=3).contains(&version) {
            return Err(GgufError::UnsupportedVersion(version));
        }
        let tensor_count = reader.u64()?;
        let key_count = reader.u64()?;

        let values = read_values(&mut reader, key_count)?;
        let tensors = read_tensors(&mut reader, tensor_count, values.alignment()?)?;

        let number = |key: &str| values.number(key);
        let of_model = |key: &str| values.number(&values.key_of_model(key));
        let head_count_kv = match values
            .0
            .get(&values.key_of_model("attention.head_count_kv"))
        {
            Some(Value::Number(count)) => Some(PerLayer::Same(*count)),
            Some(Value::Numbers(counts)) => Some(PerLayer::Each(counts.clone())),
            _ => None,
        };
        let sliding_window_pattern = match values
            .0
            .get(&values.key_of_model("attention.sliding_window_pattern"))
        {
            Some(Value::Numbers(layers)) => Some(layers.iter().map(|&layer| layer != 0).collect()),
            _ => None,
        };
        // The file name comes first: file_type has no numbers for names such as UD-IQ3_XXS.
        let quantization = path
            .file_stem()
            .and_then(|stem| split_quantization(&stem.to_string_lossy()).1)
            .or_else(|| file_type_name(number("general.file_type")?).map(str::to_owned));

        Ok(Self {
            version,
            architecture: values.text("general.architecture"),
            name: values.text("general.name"),
            kind: values.text("general.type"),
            size_label: values.text("general.size_label"),
            quantization,
            context_length: of_model("context_length"),
            block_count: of_model("block_count"),
            attention: Attention {
                embedding_length: of_model("embedding_length"),
                head_count: of_model("attention.head_count"),
                head_count_kv,
                key_length: of_model("attention.key_length"),
                value_length: of_model("attention.value_length"),
                full_attention_interval: of_model("full_attention_interval"),
                sliding_window: of_model("attention.sliding_window"),
                sliding_window_pattern,
                key_length_swa: of_model("attention.key_length_swa"),
                value_length_swa: of_model("attention.value_length_swa"),
            },
            expert_count: of_model("expert_count"),
            split: number("split.count").map(|count| Split {
                index: number("split.no"),
                count,
                tensor_count: number("split.tensors.count"),
            }),
            tensor_count,
            blocks_in_file: tensors.blocks,
            per_layer_token_embd_bytes: tensors.lookup_table_bytes,
        })
    }
}

fn no_magic(error: GgufError) -> GgufError {
    match error {
        GgufError::HeaderCutOff => GgufError::WrongMagic,
        other => other,
    }
}

/// Divides a file name without extension into the model's name and its quantization:
/// `Qwen4-35B-A3B-UD-IQ3_XXS` becomes `Qwen4-35B-A3B` and `UD-IQ3_XXS`.
pub fn split_quantization(stem: &str) -> (&str, Option<String>) {
    match find_quantization(stem) {
        Some((range, label)) => (before(stem, &range), Some(label)),
        None => (stem, None),
    }
}

/// What the files of a repository have in common if they only differ in the quantization:
/// `Model-Q4_K_M-mtp` and `Model-Q8_0-mtp` both become `model-mtp`.
pub(crate) fn without_quantization(stem: &str) -> String {
    match find_quantization(stem) {
        Some((range, _)) => before(stem, &range).to_lowercase() + &stem[range.end..].to_lowercase(),
        None => stem.to_lowercase(),
    }
}

fn before<'a>(stem: &'a str, quantization: &Range<usize>) -> &'a str {
    stem[..quantization.start].trim_end_matches(['-', '.', '_'])
}

fn find_quantization(stem: &str) -> Option<(Range<usize>, String)> {
    let mut found = None;
    let mut start = 0;
    let mut dynamic_start = None;
    for part in stem.split_inclusive(['-', '.']) {
        let word = part.trim_end_matches(['-', '.']);
        if is_quantization(word) {
            // The last match wins, because a model name can also contain something like "q4".
            let label = word.to_ascii_uppercase();
            let end = start + word.len();
            found = Some(match dynamic_start {
                // Unsloth marks its own mixtures with "UD".
                Some(dynamic) => (dynamic..end, format!("UD-{label}")),
                None => (start..end, label),
            });
        }
        dynamic_start = part.eq_ignore_ascii_case("UD-").then_some(start);
        start += part.len();
    }
    found
}

/// `Q4_K_M`, `IQ3_XXS`, `TQ1_0`, `Q8`, `F16`, `MXFP4`, in upper or lower case.
fn is_quantization(word: &str) -> bool {
    let word = word.to_ascii_uppercase();
    const WHOLE: [&str; 7] = ["F16", "F32", "F64", "BF16", "MXFP4", "MXFP4_MOE", "NVFP4"];
    if WHOLE.contains(&word.as_str()) {
        return true;
    }
    let digits = ["IQ", "TQ", "Q"]
        .iter()
        .find_map(|prefix| word.strip_prefix(prefix));
    let Some(rest) = digits else { return false };
    let mut groups = rest.split('_');
    let bits = groups.next().unwrap_or_default();
    bits.len() == 1
        && bits.bytes().all(|byte| byte.is_ascii_digit())
        && groups.all(|group| {
            (1..=3).contains(&group.len()) && group.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

/// Names of `enum llama_ftype` in llama.cpp.
fn file_type_name(file_type: u64) -> Option<&'static str> {
    /// Set when the converter only guessed the type.
    const GUESSED: u64 = 1024;
    Some(match file_type & !GUESSED {
        0 => "F32",
        1 => "F16",
        2 => "Q4_0",
        3 => "Q4_1",
        7 => "Q8_0",
        8 => "Q5_0",
        9 => "Q5_1",
        10 => "Q2_K",
        11 => "Q3_K_S",
        12 => "Q3_K_M",
        13 => "Q3_K_L",
        14 => "Q4_K_S",
        15 => "Q4_K_M",
        16 => "Q5_K_S",
        17 => "Q5_K_M",
        18 => "Q6_K",
        19 => "IQ2_XXS",
        20 => "IQ2_XS",
        21 => "Q2_K_S",
        22 => "IQ3_XS",
        23 => "IQ3_XXS",
        24 => "IQ1_S",
        25 => "IQ4_NL",
        26 => "IQ3_S",
        27 => "IQ3_M",
        28 => "IQ2_S",
        29 => "IQ2_M",
        30 => "IQ4_XS",
        31 => "IQ1_M",
        32 => "BF16",
        36 => "TQ1_0",
        37 => "TQ2_0",
        38 => "MXFP4",
        39 => "NVFP4",
        _ => return None,
    })
}

enum Value {
    Number(u64),
    Numbers(Vec<u64>),
    Text(String),
    /// Read past, but not kept.
    Skipped,
}

/// The few values this module needs, by their full key.
struct Values(HashMap<String, Value>);

impl Values {
    fn number(&self, key: &str) -> Option<u64> {
        match self.0.get(key) {
            Some(Value::Number(number)) => Some(*number),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> Option<String> {
        match self.0.get(key) {
            Some(Value::Text(text)) => Some(text.clone()),
            _ => None,
        }
    }

    /// `<architecture>.<key>`. Works for any architecture, because new ones appear all the time.
    fn key_of_model(&self, key: &str) -> String {
        match self.0.get("general.architecture") {
            Some(Value::Text(architecture)) => format!("{architecture}.{key}"),
            _ => String::new(),
        }
    }

    fn alignment(&self) -> Result<u64, GgufError> {
        match self.0.get("general.alignment") {
            None => Ok(DEFAULT_ALIGNMENT),
            Some(Value::Number(alignment)) if alignment.is_power_of_two() => Ok(*alignment),
            Some(_) => Err(GgufError::Damaged("the alignment is not a power of two")),
        }
    }
}

fn is_needed(key: &str) -> bool {
    const FIXED: [&str; 9] = [
        "general.alignment",
        "general.architecture",
        "general.file_type",
        "general.name",
        "general.size_label",
        "general.type",
        "split.count",
        "split.no",
        "split.tensors.count",
    ];
    // The architecture may be written after these keys, so only the end can be compared here.
    const OF_MODEL: [&str; 13] = [
        ".attention.head_count",
        ".attention.head_count_kv",
        ".attention.key_length",
        ".attention.key_length_swa",
        ".attention.sliding_window",
        ".attention.sliding_window_pattern",
        ".attention.value_length",
        ".attention.value_length_swa",
        ".block_count",
        ".context_length",
        ".embedding_length",
        ".expert_count",
        ".full_attention_interval",
    ];
    FIXED.contains(&key) || OF_MODEL.iter().any(|end| key.ends_with(end))
}

fn read_values(reader: &mut Reader<impl Source>, count: u64) -> Result<Values, GgufError> {
    if count > MAX_KEYS {
        return Err(GgufError::TooLarge("too many keys"));
    }
    let mut values = HashMap::new();
    for _ in 0..count {
        let key = reader.name("a key is not valid text")?;
        let value_type = reader.u32()?;
        if !is_needed(&key) {
            reader.skip_value(value_type, 0)?;
            continue;
        }
        let value = reader.value(value_type)?;
        if values.insert(key, value).is_some() {
            return Err(GgufError::Damaged("a key appears twice"));
        }
    }
    Ok(Values(values))
}

struct Tensors {
    lookup_table_bytes: Option<u64>,
    blocks: u64,
}

/// Checks that the data of all tensors is inside the file.
fn read_tensors(
    reader: &mut Reader<impl Source>,
    count: u64,
    alignment: u64,
) -> Result<Tensors, GgufError> {
    const DAMAGED: GgufError = GgufError::Damaged("a tensor has an impossible size");
    if count > MAX_TENSORS {
        return Err(GgufError::TooLarge("too many tensors"));
    }

    let mut offsets = Vec::new();
    let mut lookup_table = None;
    let mut blocks = HashSet::new();
    // Where the data of the last tensor ends, counted from the start of all tensor data.
    let mut data_bytes = 0;
    for _ in 0..count {
        let name = reader.name("a tensor name is not valid text")?;
        let dimensions = reader.u32()?;
        if dimensions > MAX_DIMENSIONS {
            return Err(GgufError::Damaged("a tensor has too many dimensions"));
        }
        let mut elements: u64 = 1;
        for _ in 0..dimensions {
            elements = elements.checked_mul(reader.u64()?).ok_or(DAMAGED)?;
        }
        let tensor_type = reader.u32()?;
        let offset = reader.u64()?;

        // For types this version does not know, at least the start must be inside the file.
        let bytes = match block_layout(tensor_type) {
            Some((block, bytes)) => elements.div_ceil(block).checked_mul(bytes).ok_or(DAMAGED)?,
            None => 0,
        };
        data_bytes = data_bytes.max(offset.checked_add(bytes).ok_or(DAMAGED)?);
        offsets.push(offset);
        if name.starts_with(LOOKUP_TABLE) {
            lookup_table = Some(offset);
        }
        let block = name
            .strip_prefix("blk.")
            .and_then(|rest| rest.split('.').next()?.parse::<u64>().ok());
        blocks.extend(block);
    }
    let blocks = blocks.len() as u64;
    if count == 0 {
        return Ok(Tensors {
            lookup_table_bytes: None,
            blocks,
        });
    }

    let data_start = reader
        .position
        .checked_next_multiple_of(alignment)
        .ok_or(DAMAGED)?;
    let expected = data_start.checked_add(data_bytes).ok_or(DAMAGED)?;
    if expected > reader.file_bytes {
        return Err(GgufError::DataCutOff {
            expected,
            actual: reader.file_bytes,
        });
    }

    // A tensor reaches to the next one, the last one to the end of the file.
    let lookup_table_bytes = lookup_table.map(|start| {
        let end = offsets
            .into_iter()
            .filter(|&offset| offset > start)
            .min()
            .unwrap_or(reader.file_bytes - data_start);
        end - start
    });
    Ok(Tensors {
        lookup_table_bytes,
        blocks,
    })
}

/// Elements per block and bytes per block of `enum ggml_type` in llama.cpp.
fn block_layout(tensor_type: u32) -> Option<(u64, u64)> {
    Some(match tensor_type {
        0 | 26 => (1, 4),      // F32, I32
        1 | 25 | 30 => (1, 2), // F16, I16, BF16
        24 => (1, 1),          // I8
        27 | 28 => (1, 8),     // I64, F64
        2 | 20 => (32, 18),    // Q4_0, IQ4_NL
        3 => (32, 20),         // Q4_1
        6 => (32, 22),         // Q5_0
        7 => (32, 24),         // Q5_1
        8 => (32, 34),         // Q8_0
        10 => (256, 84),       // Q2_K
        11 | 21 => (256, 110), // Q3_K, IQ3_S
        12 => (256, 144),      // Q4_K
        13 => (256, 176),      // Q5_K
        14 => (256, 210),      // Q6_K
        16 | 35 => (256, 66),  // IQ2_XXS, TQ2_0
        17 => (256, 74),       // IQ2_XS
        18 => (256, 98),       // IQ3_XXS
        19 => (256, 50),       // IQ1_S
        22 => (256, 82),       // IQ2_S
        23 => (256, 136),      // IQ4_XS
        29 => (256, 56),       // IQ1_M
        34 => (256, 54),       // TQ1_0
        39 => (32, 17),        // MXFP4
        _ => return None,
    })
}

struct Reader<S> {
    inner: S,
    position: u64,
    file_bytes: u64,
}

/// The source has ended before the size that was promised.
fn cut_off(error: io::Error) -> GgufError {
    match error.kind() {
        ErrorKind::UnexpectedEof => GgufError::HeaderCutOff,
        _ => error.into(),
    }
}

impl<S: Source> Reader<S> {
    /// Must be called before anything is read, skipped or allocated.
    fn advance(&mut self, bytes: u64) -> Result<(), GgufError> {
        let end = self.position.checked_add(bytes);
        match end {
            Some(end) if end <= self.file_bytes.min(MAX_HEADER_BYTES) => {
                self.position = end;
                Ok(())
            }
            Some(end) if end <= self.file_bytes => Err(GgufError::TooLarge("more than 256 MB")),
            _ => Err(GgufError::HeaderCutOff),
        }
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], GgufError> {
        self.advance(N as u64)?;
        let mut bytes = [0; N];
        self.inner.read_exact(&mut bytes).map_err(cut_off)?;
        Ok(bytes)
    }

    fn skip(&mut self, bytes: u64) -> Result<(), GgufError> {
        self.advance(bytes)?;
        self.inner.skip(bytes).map_err(cut_off)
    }

    fn u32(&mut self) -> Result<u32, GgufError> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn u64(&mut self) -> Result<u64, GgufError> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }

    /// `length` must already be limited by the caller.
    fn text(&mut self, length: u64) -> Result<Vec<u8>, GgufError> {
        self.advance(length)?;
        let length = usize::try_from(length).map_err(|_| GgufError::HeaderCutOff)?;
        let mut bytes = vec![0; length];
        self.inner.read_exact(&mut bytes).map_err(cut_off)?;
        Ok(bytes)
    }

    /// The name of a key or tensor.
    fn name(&mut self, invalid: &'static str) -> Result<String, GgufError> {
        let length = self.u64()?;
        if length > MAX_KEY_BYTES {
            return Err(self.too_long(length));
        }
        String::from_utf8(self.text(length)?).map_err(|_| GgufError::Damaged(invalid))
    }

    fn too_long(&self, length: u64) -> GgufError {
        if length > self.file_bytes.saturating_sub(self.position) {
            GgufError::HeaderCutOff
        } else {
            GgufError::TooLarge("a name is too long")
        }
    }

    fn value(&mut self, value_type: u32) -> Result<Value, GgufError> {
        match value_type {
            value_type::STRING => {
                let length = self.u64()?;
                if length > MAX_TEXT_BYTES {
                    self.skip(length)?;
                    return Ok(Value::Skipped);
                }
                let bytes = self.text(length)?;
                Ok(Value::Text(String::from_utf8_lossy(&bytes).into_owned()))
            }
            value_type::ARRAY => {
                let element_type = self.u32()?;
                let count = self.u64()?;
                if count > MAX_KEPT_NUMBERS || !is_integer(element_type) {
                    self.skip_elements(element_type, count, 0)?;
                    return Ok(Value::Skipped);
                }
                let mut numbers = Some(Vec::new());
                for _ in 0..count {
                    let number = self.integer(element_type)?;
                    numbers = numbers.zip(number).map(|(mut numbers, number)| {
                        numbers.push(number);
                        numbers
                    });
                }
                Ok(numbers.map_or(Value::Skipped, Value::Numbers))
            }
            _ if is_integer(value_type) => Ok(match self.integer(value_type)? {
                Some(number) => Value::Number(number),
                None => Value::Skipped,
            }),
            _ => {
                self.skip_value(value_type, 0)?;
                Ok(Value::Skipped)
            }
        }
    }

    /// Reads any integer type or a boolean. Negative numbers give `None`: no value needed here
    /// can be negative.
    fn integer(&mut self, value_type: u32) -> Result<Option<u64>, GgufError> {
        Ok(match value_type {
            value_type::U8 | value_type::BOOL => Some(self.bytes::<1>()?[0].into()),
            value_type::I8 => u64::try_from(i8::from_le_bytes(self.bytes()?)).ok(),
            value_type::U16 => Some(u16::from_le_bytes(self.bytes()?).into()),
            value_type::I16 => u64::try_from(i16::from_le_bytes(self.bytes()?)).ok(),
            value_type::U32 => Some(self.u32()?.into()),
            value_type::I32 => u64::try_from(i32::from_le_bytes(self.bytes()?)).ok(),
            value_type::U64 => Some(self.u64()?),
            value_type::I64 => u64::try_from(i64::from_le_bytes(self.bytes()?)).ok(),
            _ => return Err(GgufError::Damaged("unknown value type")),
        })
    }

    fn skip_value(&mut self, value_type: u32, depth: u32) -> Result<(), GgufError> {
        match value_type {
            value_type::STRING => {
                let length = self.u64()?;
                self.skip(length)
            }
            value_type::ARRAY => {
                if depth >= MAX_NESTED_ARRAYS {
                    return Err(GgufError::Damaged("lists are nested too deeply"));
                }
                let element_type = self.u32()?;
                let count = self.u64()?;
                self.skip_elements(element_type, count, depth + 1)
            }
            _ => match fixed_size(value_type) {
                Some(bytes) => self.skip(bytes),
                None => Err(GgufError::Damaged("unknown value type")),
            },
        }
    }

    fn skip_elements(
        &mut self,
        element_type: u32,
        count: u64,
        depth: u32,
    ) -> Result<(), GgufError> {
        if let Some(bytes) = fixed_size(element_type) {
            return self.skip(count.checked_mul(bytes).ok_or(GgufError::HeaderCutOff)?);
        }
        // Every element takes at least 8 bytes of the header, so the loop ends at the latest at
        // MAX_HEADER_BYTES, whatever `count` says.
        for _ in 0..count {
            self.skip_value(element_type, depth)?;
        }
        Ok(())
    }
}

/// Numbers of the value types in the GGUF specification.
mod value_type {
    pub const U8: u32 = 0;
    pub const I8: u32 = 1;
    pub const U16: u32 = 2;
    pub const I16: u32 = 3;
    pub const U32: u32 = 4;
    pub const I32: u32 = 5;
    pub const F32: u32 = 6;
    pub const BOOL: u32 = 7;
    pub const STRING: u32 = 8;
    pub const ARRAY: u32 = 9;
    pub const U64: u32 = 10;
    pub const I64: u32 = 11;
    pub const F64: u32 = 12;
}

fn fixed_size(value_type: u32) -> Option<u64> {
    Some(match value_type {
        value_type::U8 | value_type::I8 | value_type::BOOL => 1,
        value_type::U16 | value_type::I16 => 2,
        value_type::U32 | value_type::I32 | value_type::F32 => 4,
        value_type::U64 | value_type::I64 | value_type::F64 => 8,
        _ => return None,
    })
}

fn is_integer(value_type: u32) -> bool {
    !matches!(value_type, value_type::F32 | value_type::F64) && fixed_size(value_type).is_some()
}

/// Builds small GGUF files for tests.
#[cfg(test)]
pub(crate) mod testing {
    use super::value_type;

    pub struct GgufBuilder {
        pub version: u32,
        keys: u64,
        key_bytes: Vec<u8>,
        tensors: u64,
        tensor_bytes: Vec<u8>,
        data_bytes: u64,
    }

    pub fn text(value: &str) -> Vec<u8> {
        let mut bytes = (value.len() as u64).to_le_bytes().to_vec();
        bytes.extend(value.as_bytes());
        bytes
    }

    impl GgufBuilder {
        pub fn new() -> Self {
            Self {
                version: 3,
                keys: 0,
                key_bytes: Vec::new(),
                tensors: 0,
                tensor_bytes: Vec::new(),
                data_bytes: 0,
            }
        }

        /// A complete model as the scanner expects it: more tensors than blocks.
        pub fn model(architecture: &str) -> Self {
            Self::new()
                .string("general.architecture", architecture)
                .string("general.type", "model")
                .number(&format!("{architecture}.block_count"), 2)
                .number(&format!("{architecture}.context_length"), 4096)
                .tensor("blk.0.weight", 32)
                .tensor("blk.1.weight", 32)
                .tensor("output.weight", 32)
        }

        pub fn raw(mut self, key: &str, value_type: u32, value: &[u8]) -> Self {
            self.keys += 1;
            self.key_bytes.extend(text(key));
            self.key_bytes.extend(value_type.to_le_bytes());
            self.key_bytes.extend(value);
            self
        }

        pub fn string(self, key: &str, value: &str) -> Self {
            self.raw(key, value_type::STRING, &text(value))
        }

        pub fn number(self, key: &str, value: u32) -> Self {
            self.raw(key, value_type::U32, &value.to_le_bytes())
        }

        pub fn array(self, key: &str, element_type: u32, count: u64, elements: &[u8]) -> Self {
            let mut bytes = element_type.to_le_bytes().to_vec();
            bytes.extend(count.to_le_bytes());
            bytes.extend(elements);
            self.raw(key, value_type::ARRAY, &bytes)
        }

        /// A tensor of F32 values that follows the previous one.
        pub fn tensor(self, name: &str, elements: u64) -> Self {
            let offset = self.data_bytes;
            let mut next = self.raw_tensor(name, &[elements], 0, offset);
            next.data_bytes = (offset + elements * 4).next_multiple_of(32);
            next
        }

        pub fn raw_tensor(
            mut self,
            name: &str,
            dimensions: &[u64],
            tensor_type: u32,
            offset: u64,
        ) -> Self {
            self.tensors += 1;
            self.tensor_bytes.extend(text(name));
            self.tensor_bytes
                .extend((dimensions.len() as u32).to_le_bytes());
            for dimension in dimensions {
                self.tensor_bytes.extend(dimension.to_le_bytes());
            }
            self.tensor_bytes.extend(tensor_type.to_le_bytes());
            self.tensor_bytes.extend(offset.to_le_bytes());
            self
        }

        /// The header with any counts, for files that lie about them.
        pub fn header_with(&self, tensors: u64, keys: u64) -> Vec<u8> {
            let mut bytes = b"GGUF".to_vec();
            bytes.extend(self.version.to_le_bytes());
            bytes.extend(tensors.to_le_bytes());
            bytes.extend(keys.to_le_bytes());
            bytes.extend(&self.key_bytes);
            bytes.extend(&self.tensor_bytes);
            bytes
        }

        pub fn header(&self) -> Vec<u8> {
            self.header_with(self.tensors, self.keys)
        }

        pub fn build(&self) -> Vec<u8> {
            let mut bytes = self.header();
            let data_start = bytes.len().next_multiple_of(32);
            bytes.resize(data_start + self.data_bytes as usize, 7);
            bytes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{GgufBuilder, text};
    use super::*;

    fn read_named(name: &str, bytes: &[u8]) -> Result<GgufInfo, GgufError> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        GgufInfo::read(&path)
    }

    fn read(bytes: &[u8]) -> Result<GgufInfo, GgufError> {
        read_named("file.gguf", bytes)
    }

    #[test]
    fn valid_file() {
        let bytes = GgufBuilder::new()
            // On purpose before the architecture: the order of keys is not fixed.
            .number("qwen4exp.block_count", 41)
            .string("general.architecture", "qwen4exp")
            .string("general.type", "model")
            .string("general.name", "Qwen4 35B")
            .string("general.size_label", "35B-A3B")
            .number("general.file_type", 23)
            .raw(
                "qwen4exp.context_length",
                value_type::U64,
                &1_048_576u64.to_le_bytes(),
            )
            .number("qwen4exp.embedding_length", 2048)
            .number("qwen4exp.attention.head_count", 16)
            .number("qwen4exp.attention.head_count_kv", 2)
            .number("qwen4exp.attention.key_length", 256)
            .number("qwen4exp.attention.value_length", 256)
            .number("qwen4exp.full_attention_interval", 4)
            .number("qwen4exp.expert_count", 256)
            .raw("split.no", value_type::U16, &0u16.to_le_bytes())
            .raw("split.count", value_type::U16, &2u16.to_le_bytes())
            .raw(
                "split.tensors.count",
                value_type::I32,
                &912i32.to_le_bytes(),
            )
            .tensor("a", 8)
            .tensor("per_layer_token_embd.weight", 100)
            .tensor("b", 8)
            .build();
        let info = read_named("Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf", &bytes).unwrap();
        let expected = GgufInfo {
            version: 3,
            architecture: Some("qwen4exp".into()),
            name: Some("Qwen4 35B".into()),
            kind: Some("model".into()),
            size_label: Some("35B-A3B".into()),
            quantization: Some("UD-IQ3_XXS".into()),
            context_length: Some(1_048_576),
            block_count: Some(41),
            attention: Attention {
                embedding_length: Some(2048),
                head_count: Some(16),
                head_count_kv: Some(PerLayer::Same(2)),
                key_length: Some(256),
                value_length: Some(256),
                full_attention_interval: Some(4),
                ..Attention::default()
            },
            expert_count: Some(256),
            split: Some(Split {
                index: Some(0),
                count: 2,
                tensor_count: Some(912),
            }),
            tensor_count: 3,
            blocks_in_file: 0,
            // 400 bytes, and 16 more to the start of the next tensor
            per_layer_token_embd_bytes: Some(416),
        };
        assert_eq!(info, expected);
    }

    #[test]
    fn version_2_and_a_lookup_table_at_the_end() {
        let mut file = GgufBuilder::model("a").tensor("per_layer_token_embd.weight", 8);
        file.version = 2;
        let info = read(&file.build()).unwrap();
        assert_eq!(info.version, 2);
        assert_eq!(info.per_layer_token_embd_bytes, Some(32));
    }

    #[test]
    fn arrays_are_skipped_or_kept_per_layer() {
        let tokens: Vec<u8> = (0..5000).flat_map(|n| text(&format!("t{n}"))).collect();
        let nested = {
            let mut inner = value_type::U8.to_le_bytes().to_vec();
            inner.extend(3u64.to_le_bytes());
            inner.extend([1, 2, 3]);
            inner.repeat(2)
        };
        let counts: Vec<u8> = [8i32, 8, 1].iter().flat_map(|n| n.to_le_bytes()).collect();
        let bytes = GgufBuilder::new()
            .string("general.architecture", "gemma4")
            .array("tokenizer.ggml.tokens", value_type::STRING, 5000, &tokens)
            .array("tokenizer.ggml.scores", value_type::F32, 5000, &[0; 20_000])
            .array("some.nested.list", value_type::ARRAY, 2, &nested)
            .array(
                "gemma4.attention.head_count_kv",
                value_type::I32,
                3,
                &counts,
            )
            .number("gemma4.block_count", 3)
            .build();
        let info = read(&bytes).unwrap();
        assert_eq!(info.block_count, Some(3));
        assert_eq!(
            info.attention.head_count_kv,
            Some(PerLayer::Each(vec![8, 8, 1]))
        );
    }

    #[test]
    fn sliding_window_and_blocks_in_the_file() {
        let bytes = GgufBuilder::new()
            .string("general.architecture", "gemma4")
            .number("gemma4.block_count", 65)
            .number("gemma4.attention.sliding_window", 1024)
            .number("gemma4.attention.key_length_swa", 256)
            .number("gemma4.attention.value_length_swa", 128)
            .array(
                "gemma4.attention.sliding_window_pattern",
                value_type::BOOL,
                3,
                &[1, 1, 0],
            )
            .tensor("output.weight", 8)
            .tensor("blk.0.a.weight", 8)
            .tensor("blk.0.b.weight", 8)
            .tensor("blk.64.a.weight", 8)
            .tensor("blk.x.a.weight", 8)
            .build();
        let info = read(&bytes).unwrap();
        let attention = info.attention;
        assert_eq!(attention.sliding_window, Some(1024));
        assert_eq!(attention.key_length_swa, Some(256));
        assert_eq!(attention.value_length_swa, Some(128));
        assert_eq!(
            attention.sliding_window_pattern,
            Some(vec![true, true, false])
        );
        assert_eq!(info.blocks_in_file, 2);
    }

    #[test]
    fn unknown_architecture_and_missing_keys() {
        let info = read(&GgufBuilder::model("made-up_2030").build()).unwrap();
        assert_eq!(info.architecture.as_deref(), Some("made-up_2030"));
        assert_eq!(info.block_count, Some(2));
        assert_eq!(info.context_length, Some(4096));
        assert_eq!(info.attention, Attention::default());

        let info = read(&GgufBuilder::new().number("x.block_count", 1).build()).unwrap();
        assert_eq!(info.architecture, None);
        assert_eq!(info.block_count, None);
    }

    #[test]
    fn unusable_values_do_not_make_a_model_unreadable() {
        let bytes = GgufBuilder::new()
            .string("general.architecture", "a")
            .string("general.name", &"x".repeat(5000))
            .raw("a.block_count", value_type::I32, &(-1i32).to_le_bytes())
            .raw("a.context_length", value_type::F32, &1f32.to_le_bytes())
            .build();
        let info = read(&bytes).unwrap();
        assert_eq!(info.name, None);
        assert_eq!(info.block_count, None);
        assert_eq!(info.context_length, None);
    }

    #[test]
    fn other_files_are_rejected() {
        for bytes in [&b""[..], b"GG", b"PK\x03\x04 something else", &[0; 64]] {
            assert!(matches!(read(bytes), Err(GgufError::WrongMagic)));
        }
        for version in [0, 1, 4, 3u32.swap_bytes()] {
            let mut file = GgufBuilder::model("a");
            file.version = version;
            let error = read(&file.build()).unwrap_err();
            assert!(matches!(error, GgufError::UnsupportedVersion(found) if found == version));
        }
    }

    #[test]
    fn every_truncated_file_is_an_error() {
        let file =
            GgufBuilder::model("a").array("list", value_type::STRING, 2, &text("ab").repeat(2));
        let bytes = file.build();
        assert!(read(&bytes).is_ok());
        for length in 0..bytes.len() {
            let error = read(&bytes[..length]).unwrap_err();
            let expected = match length {
                0..4 => matches!(error, GgufError::WrongMagic),
                _ if length < file.header().len() => matches!(error, GgufError::HeaderCutOff),
                _ => matches!(error, GgufError::DataCutOff { .. }),
            };
            assert!(expected, "{length} bytes: {error}");
        }
    }

    #[test]
    fn damaged_bytes_never_panic() {
        let bytes = GgufBuilder::model("a")
            .array("list", value_type::STRING, 2, &text("ab").repeat(2))
            .build();
        for index in 0..bytes.len() {
            for value in [0, 1, 0x7f, 0x80, 0xff] {
                let mut damaged = bytes.clone();
                damaged[index] = value;
                // Many of these are still valid files. Only panics and endless loops are wrong.
                let _ = read(&damaged);
            }
        }
    }

    #[test]
    fn absurd_lengths_are_errors() {
        let huge = [u64::MAX, u64::MAX / 2, 1 << 62, 1 << 40];
        for length in huge {
            let bytes = length.to_le_bytes();
            let files = [
                GgufBuilder::new().raw("general.name", value_type::STRING, &bytes),
                GgufBuilder::new().raw("other", value_type::STRING, &bytes),
                GgufBuilder::new().array("other", value_type::STRING, length, &[]),
                GgufBuilder::new().array("other", value_type::U64, length, &[]),
                GgufBuilder::new().array("other", value_type::ARRAY, length, &[]),
                GgufBuilder::new().array("a.block_count", value_type::U32, length, &[]),
            ];
            for file in files {
                assert!(matches!(read(&file.build()), Err(GgufError::HeaderCutOff)));
            }

            // Key name and tensor name
            let mut key = GgufBuilder::new().header_with(0, 1);
            key.extend(bytes);
            assert!(matches!(read(&key), Err(GgufError::HeaderCutOff)));
            let mut tensor = GgufBuilder::new().header_with(1, 0);
            tensor.extend(bytes);
            assert!(matches!(read(&tensor), Err(GgufError::HeaderCutOff)));

            let counts = GgufBuilder::new();
            for header in [counts.header_with(0, length), counts.header_with(length, 0)] {
                assert!(matches!(read(&header), Err(GgufError::TooLarge(_))));
            }

            for (dimensions, offset) in [(vec![length, 4], 0), (vec![4], length)] {
                let file = GgufBuilder::new().raw_tensor("t", &dimensions, 0, offset);
                assert!(matches!(
                    read(&file.build()),
                    Err(GgufError::Damaged(_) | GgufError::DataCutOff { .. })
                ));
            }
        }
    }

    /// Something that is loaded, and can end too early
    struct Stream<'a>(&'a [u8]);

    impl Read for Stream<'_> {
        /// In small pieces, like from the network
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let length = buffer.len().min(7);
            self.0.read(&mut buffer[..length])
        }
    }

    impl Source for Stream<'_> {}

    #[test]
    fn a_header_that_is_loaded() {
        let file = GgufBuilder::model("a")
            .array("list", value_type::STRING, 2, &text("ab").repeat(2))
            .array("numbers", value_type::U64, 9, &[1; 72])
            .tensor("per_layer_token_embd.weight", 8);
        let (header, bytes) = (file.header(), file.build());
        let path = Path::new("M-Q4_0.gguf");
        let load = |start| GgufInfo::read_from(Stream(start), bytes.len() as u64, path);

        // The rest of the file is not needed.
        let whole = read_named("M-Q4_0.gguf", &bytes).unwrap();
        assert_eq!(load(&header).unwrap(), whole);
        for length in 0..header.len() {
            let error = load(&header[..length]).unwrap_err();
            let expected = match length {
                0..4 => matches!(error, GgufError::WrongMagic),
                _ => matches!(error, GgufError::HeaderCutOff),
            };
            assert!(expected, "{length} bytes: {error}");
        }
    }

    #[test]
    fn deep_nesting_and_strange_types_are_errors() {
        let mut list = Vec::new();
        for _ in 0..1000 {
            list.extend(value_type::ARRAY.to_le_bytes());
            list.extend(1u64.to_le_bytes());
        }
        let file = GgufBuilder::new().raw("list", value_type::ARRAY, &list);
        assert!(matches!(read(&file.build()), Err(GgufError::Damaged(_))));

        for key in ["list", "general.name"] {
            let file = GgufBuilder::new().raw(key, 99, &[0; 8]);
            assert!(matches!(read(&file.build()), Err(GgufError::Damaged(_))));
        }
        let file = GgufBuilder::new().raw_tensor("t", &[1; 9], 0, 0);
        assert!(matches!(read(&file.build()), Err(GgufError::Damaged(_))));
        for alignment in [0, 3] {
            let file = GgufBuilder::model("a").number("general.alignment", alignment);
            assert!(matches!(read(&file.build()), Err(GgufError::Damaged(_))));
        }
        let file = GgufBuilder::model("a").string("general.architecture", "b");
        assert!(matches!(read(&file.build()), Err(GgufError::Damaged(_))));
    }

    #[test]
    fn a_header_larger_than_the_limit_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("large.gguf");
        let count = MAX_HEADER_BYTES * 2;
        let header = GgufBuilder::new()
            .array("list", value_type::U8, count, &[])
            .header();
        std::fs::write(&path, header).unwrap();
        // A sparse file: it only claims to be large.
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(count * 2).unwrap();
        assert!(matches!(GgufInfo::read(&path), Err(GgufError::TooLarge(_))));
    }

    #[test]
    fn quantization_from_the_file_name() {
        for (stem, name, quantization) in [
            (
                "Qwen4-35B-A3B-UD-IQ3_XXS",
                "Qwen4-35B-A3B",
                Some("UD-IQ3_XXS"),
            ),
            ("gemma-4-12B-it-Q4_K_M", "gemma-4-12B-it", Some("Q4_K_M")),
            (
                "nomic-embed-text-v1.5.Q4_K_M",
                "nomic-embed-text-v1.5",
                Some("Q4_K_M"),
            ),
            (
                "mmproj-Ornith-1.5-35B-A3B-f16",
                "mmproj-Ornith-1.5-35B-A3B",
                Some("F16"),
            ),
            ("model-q8_0", "model", Some("Q8_0")),
            ("model-UD-Q4_K_XL", "model", Some("UD-Q4_K_XL")),
            ("model-MXFP4_MOE", "model", Some("MXFP4_MOE")),
            ("Q4_K_M", "", Some("Q4_K_M")),
            ("Qwen3.8-27B", "Qwen3.8-27B", None),
            ("Qwen3.8-27B-MLX-4bit", "Qwen3.8-27B-MLX-4bit", None),
            ("QwQ-32B", "QwQ-32B", None),
            ("", "", None),
        ] {
            let (found_name, found) = split_quantization(stem);
            assert_eq!((found_name, found.as_deref()), (name, quantization));
        }
    }

    #[test]
    fn names_that_only_differ_in_the_quantization() {
        for (stem, expected) in [
            ("Qwen4-35B-A3B-UD-IQ3_XXS", "qwen4-35b-a3b"),
            ("Qwen3.6-35B-A3B-MXFP4_MOE", "qwen3.6-35b-a3b"),
            ("Model-Q4_K_M-mtp", "model-mtp"),
            ("Model.q8_0-MTP", "model-mtp"),
            ("Model-LoRA", "model-lora"),
            ("Q4_K_M", ""),
            ("", ""),
        ] {
            assert_eq!(without_quantization(stem), expected);
        }
    }

    #[test]
    fn quantization_from_the_header() {
        let file = GgufBuilder::model("a").number("general.file_type", 1024 + 15);
        let quantization = |name| read_named(name, &file.build()).unwrap().quantization;
        assert_eq!(quantization("sha256-1234").as_deref(), Some("Q4_K_M"));
        assert_eq!(quantization("model-Q3_K_L.gguf").as_deref(), Some("Q3_K_L"));

        let file = GgufBuilder::model("a").number("general.file_type", 9999);
        assert_eq!(read(&file.build()).unwrap().quantization, None);
    }
}
