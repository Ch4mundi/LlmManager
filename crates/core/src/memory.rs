//! Judges whether a model fits into the memory that macOS gives the GPU.
//!
//! Need = weights + context cache + working space, with a completely filled context. All of it is
//! calculated from file sizes and headers, nothing is measured. Therefore every number is an
//! [`Estimate`], which cannot be read without its quality (about, at most, at least, unknown).
//!
//! Not included, because it is normal memory outside the GPU limit: prompts that llama-server
//! keeps for later (`--cache-ram`). The small state of fixed size that some layers have instead
//! of a cache is part of the working space.

use std::ops::Add;
use std::path::{Path, PathBuf};
use std::{fs, io};

use crate::gguf::{GgufInfo, PerLayer};
use crate::mlx::{LayerType, MlxLayout};
use crate::model::{Format, Model, Source, Status};
use crate::registry::{Entry, Runner};
use crate::{splash, system};

/// hermes does not work with less.
pub const DEFAULT_CONTEXT: u64 = 65_536;

const COMMON_CONTEXTS: [u64; 4] = [32_768, 65_536, 131_072, 262_144];

/// Above this size, llama.cpp leaves the lookup table on the SSD (`--lazy-mode auto`).
const LAZY_TABLE_BYTES: u64 = 4 << 30;
const MIN_WORKING_SPACE: u64 = 500_000_000;
/// Default of `--ubatch-size`
const LLAMA_BATCH: u64 = 512;
/// The largest step in which MLX reads a prompt
const MLX_BATCH: u64 = 2048;

/// What Splash 1.9.3 takes, from its own plan for Qwen4-35B-A3B (`memory_plan` in `/status`, 06-01)
mod in_splash {
    /// It stays this far below the limit of the GPU.
    pub const MARGIN: u64 = 1 << 30;
    /// The model that guesses the next tokens
    pub const DRAFT: u64 = 406_208_512;
    /// Everything that is there without any prompt
    pub const WORKING_SPACE: u64 = 1_838_844_232;
    /// Kept free for the state of a prompt, besides the cache
    pub const STATE: u64 = 263_639_720;
    /// It reserves the cache of two full contexts.
    pub const CONTEXTS: u64 = 2;
    /// Cache of the format `int8` in 1000 parts of a cache with 16 bits, with its scales
    pub const CACHE_PER_MILLE: u64 = 539;
    /// At most one part in this many of the weights may come from the SSD. Measured was 1 in 20, and
    /// the documents of Splash show about 1 in 3. Nobody knows what becomes of less.
    pub const LARGEST_PART: u64 = 3;
    /// These flags change the plan in a way that nobody has measured.
    pub const UNKNOWN_EFFECT: [&str; 10] = [
        "--mmproj",
        "--lora",
        "--loop-adapter",
        "--draft-model",
        "--weights",
        "--kv-format",
        "--expert-memory",
        "--ple-memory",
        "--sparse-kv-memory",
        "--state-format",
    ];
}

/// The context for the first estimate of a model.
pub fn default_context(model: &Model) -> u64 {
    max_context(model).map_or(DEFAULT_CONTEXT, |max| max.min(DEFAULT_CONTEXT))
}

/// A maximum of 0 says nothing.
fn max_context(model: &Model) -> Option<u64> {
    model.max_context.filter(|&max| max > 0)
}

/// The contexts to choose from: common sizes up to the maximum of the model, and the maximum itself.
pub fn context_choices(model: &Model) -> Vec<u64> {
    let mut choices = COMMON_CONTEXTS.to_vec();
    if let Some(max) = max_context(model) {
        choices.retain(|&context| context < max);
        choices.push(max);
    }
    choices
}

/// A calculated number of bytes: a range, of which one end may be unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    low: u64,
    high: Option<u64>,
}

/// What may be said about an [`Estimate`]. There is no variant for an exact number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstimateKind {
    About(u64),
    AtMost(u64),
    AtLeast(u64),
    Unknown,
}

impl Estimate {
    pub const UNKNOWN: Self = Self { low: 0, high: None };

    pub const fn about(bytes: u64) -> Self {
        Self {
            low: bytes,
            high: Some(bytes),
        }
    }

    pub fn at_most(bytes: u64) -> Self {
        Self {
            low: 0,
            high: Some(bytes),
        }
    }

    pub fn at_least(bytes: u64) -> Self {
        Self {
            low: bytes,
            high: None,
        }
    }

    pub fn kind(self) -> EstimateKind {
        match self {
            Self::UNKNOWN => EstimateKind::Unknown,
            Self { low, high: None } => EstimateKind::AtLeast(low),
            Self {
                low,
                high: Some(high),
            } if low == high => EstimateKind::About(high),
            Self {
                high: Some(high), ..
            } => EstimateKind::AtMost(high),
        }
    }

    /// At least this much. 0 if nothing is known.
    pub fn low(self) -> u64 {
        self.low
    }

    /// At most this much, if that is known.
    pub fn high(self) -> Option<u64> {
        self.high
    }

    fn map(self, change: impl Fn(u64) -> u64) -> Self {
        Self {
            low: change(self.low),
            high: self.high.map(change),
        }
    }
}

impl Add for Estimate {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            low: self.low.saturating_add(other.low),
            high: self.high.zip(other.high).map(|(a, b)| a.saturating_add(b)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict {
    /// Needs up to 80 % of the limit
    Fits,
    /// Needs up to 100 % of the limit: big apps should be closed.
    Tight,
    TooBig,
    /// Too little is known about the model, or only the upper bound is above the limit.
    Unknown,
}

impl Verdict {
    /// The best first
    pub const ALL: [Self; 4] = [Self::Fits, Self::Tight, Self::TooBig, Self::Unknown];

    fn new(need: Estimate, limit: MemoryLimit) -> Self {
        let bytes = limit.bytes;
        match need.high {
            _ if need.low > bytes => Self::TooBig,
            Some(high) if u128::from(high) * 100 <= u128::from(bytes) * 80 => Self::Fits,
            Some(high) if high <= bytes => Self::Tight,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LimitError {
    #[error("cannot read the memory size: {0}")]
    Read(#[from] io::Error),
    #[error("sysctl does not know the memory size of this Mac")]
    NoMemorySize,
}

/// How much memory the GPU may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryLimit {
    pub bytes: u64,
    /// Nobody has set a limit, so `bytes` is about what macOS allows by default.
    pub macos_default: bool,
}

impl MemoryLimit {
    /// `wired_limit_mb` is the value of `iogpu.wired_limit_mb`, where 0 means the default.
    pub fn new(wired_limit_mb: u64, ram_bytes: u64) -> Self {
        if wired_limit_mb == 0 {
            Self {
                bytes: ram_bytes / 3 * 2,
                macos_default: true,
            }
        } else {
            Self {
                bytes: wired_limit_mb.saturating_mul(1 << 20).min(ram_bytes),
                macos_default: false,
            }
        }
    }

    /// The limit of this Mac.
    pub fn read() -> Result<Self, LimitError> {
        let (ram_bytes, wired_limit_mb) = system::limits()?;
        let ram_bytes = ram_bytes.ok_or(LimitError::NoMemorySize)?;
        // Older versions of macOS do not have this value. They use the default, like 0.
        Ok(Self::new(wired_limit_mb.unwrap_or(0), ram_bytes))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEstimate {
    pub context: u64,
    /// Everything that is loaded, including a draft model and a projector from the extra flags
    pub weights: Estimate,
    /// Lookup table that stays on the SSD, and [`Self::moved_to_ssd`]. Not part of `weights` and
    /// `need`.
    pub on_ssd_bytes: u64,
    /// Weights that would be in memory if there were more of it. Only Splash can do that.
    pub moved_to_ssd: u64,
    pub cache: Estimate,
    pub working_space: Estimate,
    pub need: Estimate,
    pub limit: MemoryLimit,
    pub verdict: Verdict,
}

/// Why there is no verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhyUnknown {
    /// Files of the model are missing or damaged.
    ModelNotReady,
    /// The extra flags name files that are not there.
    MissingFiles(Vec<PathBuf>),
    /// The extra flags name an unknown number type for the context cache.
    CacheType,
    /// The model does not say enough about itself.
    MissingValues,
    /// Only the upper bound is above the limit, so the model may fit or not.
    MaybeTooBig,
    /// The limit of this Mac could not be read.
    NoLimit,
    /// Nobody has measured what Splash needs for this model or with these flags.
    NotMeasured,
}

/// An estimate that also says why it gives no verdict, and that works without a limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub weights: Estimate,
    pub on_ssd_bytes: u64,
    /// See [`MemoryEstimate::moved_to_ssd`]
    pub moved_to_ssd: u64,
    pub cache: Estimate,
    pub working_space: Estimate,
    pub need: Estimate,
    pub limit: Option<MemoryLimit>,
    pub verdict: Verdict,
    /// Set exactly if the verdict is [`Verdict::Unknown`]
    pub why_unknown: Option<WhyUnknown>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LazyMode {
    Auto,
    On,
    Off,
}

/// The number type of the context cache: bytes for 32 numbers, because the quantized types need
/// fractions of a byte for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheType(u64);

impl CacheType {
    const F16: Self = Self(64);

    /// The types that llama-server accepts.
    fn from_name(name: &str) -> Option<Self> {
        Some(Self(match name {
            "f32" => 128,
            "f16" | "bf16" => 64,
            "f8_e4m3" => 32,
            "q8_0" => 34,
            "q5_1" => 24,
            "q5_0" => 22,
            "q4_1" => 20,
            "q4_0" | "iq4_nl" => 18,
            _ => return None,
        }))
    }
}

/// Number types of keys and values. `None` if the flags name an unknown type.
type CacheTypes = Option<(CacheType, CacheType)>;

/// What Splash may use. It chooses the rest itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplashBudget {
    Automatic,
    /// `--max-memory`
    AtMost(u64),
    /// The flags name something else than what was measured.
    Unknown,
}

impl SplashBudget {
    fn from_flags(flags: &[String]) -> Self {
        let mut budget = Self::Automatic;
        let mut flags = flags.iter().peekable();
        while let Some(flag) = flags.next() {
            let (name, value) = match flag.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (flag.as_str(), flags.peek().map(|value| value.as_str())),
            };
            if in_splash::UNKNOWN_EFFECT.contains(&name) {
                return Self::Unknown;
            }
            if name == "--max-memory" {
                budget = match value {
                    Some("auto") => Self::Automatic,
                    value => match value.and_then(splash_size) {
                        Some(bytes) => Self::AtMost(bytes),
                        None => return Self::Unknown,
                    },
                };
            }
        }
        budget
    }

    fn bytes(self, limit: MemoryLimit) -> u64 {
        let automatic = limit.bytes.saturating_sub(in_splash::MARGIN);
        match self {
            Self::AtMost(bytes) => bytes.min(automatic),
            Self::Automatic | Self::Unknown => automatic,
        }
    }
}

/// Bytes, or a number with K, M or G, as `splash serve --help` explains it
fn splash_size(text: &str) -> Option<u64> {
    let (number, unit) = match text.strip_suffix(['K', 'k', 'M', 'm', 'G', 'g']) {
        Some(number) => (number, text.chars().last()?.to_ascii_uppercase()),
        None => (text, 'B'),
    };
    let factor = match unit {
        'K' => 1 << 10,
        'M' => 1 << 20,
        'G' => 1 << 30,
        _ => 1,
    };
    let number: f64 = number.parse().ok()?;
    (number.is_finite() && number > 0.0).then_some((number * f64::from(factor)) as u64)
}

/// What the extra flags of the server mean for the memory. Without flags: [`Setup::default`].
///
/// Reads the files that the flags name, so the estimates themselves are only arithmetic and can
/// follow every change of the context at once.
#[derive(Debug, Clone)]
pub struct Setup {
    cache_types: CacheTypes,
    batch: u64,
    full_size_windows: bool,
    lazy_mode: LazyMode,
    projector: Option<Estimate>,
    draft: Option<Draft>,
    missing_files: Vec<PathBuf>,
    /// Set if Splash runs the model and not llama-server
    splash: Option<SplashBudget>,
}

#[derive(Debug, Clone)]
struct Draft {
    weights: Estimate,
    layout: Option<Layout>,
    cache_types: CacheTypes,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            cache_types: Some((CacheType::F16, CacheType::F16)),
            batch: LLAMA_BATCH,
            full_size_windows: false,
            lazy_mode: LazyMode::Auto,
            projector: None,
            draft: None,
            missing_files: Vec::new(),
            splash: None,
        }
    }
}

impl Setup {
    /// For the program of this entry
    pub fn of(runner: &Runner, flags: &[String]) -> Self {
        match runner {
            Runner::Splash { .. } => Self::for_splash(flags),
            Runner::LlamaCpp { .. } | Runner::LmStudio { .. } => Self::from_flags(flags),
        }
    }

    pub fn of_entry(entry: &Entry) -> Self {
        Self::of(&entry.runner, &entry.extra_flags)
    }

    pub fn for_splash(flags: &[String]) -> Self {
        Self {
            splash: Some(SplashBudget::from_flags(flags)),
            ..Self::default()
        }
    }

    /// For llama-server
    pub fn from_flags(flags: &[String]) -> Self {
        // Like in llama.cpp, the last one counts if a flag appears twice.
        let value = |names: &[&str]| {
            let position = flags
                .iter()
                .rposition(|flag| names.contains(&flag.as_str()))?;
            flags.get(position + 1).map(String::as_str)
        };
        let cache_type = |names: &[&str]| match value(names) {
            Some(name) => CacheType::from_name(name),
            None => Some(CacheType::F16),
        };
        let draft_path = value(&["-md", "--model-draft", "--spec-draft-model"]);
        let projector_path = value(&["-mm", "--mmproj"]);
        let missing_files = [draft_path, projector_path]
            .into_iter()
            .flatten()
            .map(PathBuf::from)
            .filter(|path| size_of(path) == Estimate::UNKNOWN)
            .collect();
        let draft = draft_path.map(|path| {
            let path = Path::new(path);
            Draft {
                weights: size_of(path),
                layout: GgufInfo::read(path).ok().as_ref().and_then(draft_layout),
                cache_types: cache_type(&["-ctkd", "--cache-type-k-draft", "--spec-draft-type-k"])
                    .zip(cache_type(&[
                        "-ctvd",
                        "--cache-type-v-draft",
                        "--spec-draft-type-v",
                    ])),
            }
        });

        Self {
            cache_types: cache_type(&["-ctk", "--cache-type-k"])
                .zip(cache_type(&["-ctv", "--cache-type-v"])),
            batch: value(&["-ub", "--ubatch-size"])
                .and_then(|batch| batch.parse().ok())
                .unwrap_or(LLAMA_BATCH),
            full_size_windows: flags.iter().any(|flag| flag == "--swa-full"),
            lazy_mode: match value(&["-lzm", "--lazy-mode"]) {
                Some("on") => LazyMode::On,
                Some("off") => LazyMode::Off,
                _ => LazyMode::Auto,
            },
            projector: projector_path.map(|path| size_of(Path::new(path))),
            draft,
            missing_files,
            splash: None,
        }
    }

    /// Files that the flags name but that are not there. llama-server would not start.
    pub fn missing_files(&self) -> &[PathBuf] {
        &self.missing_files
    }

    pub fn estimate(&self, model: &Model, context: u64, limit: MemoryLimit) -> MemoryEstimate {
        if let Some(budget) = self.splash {
            return self.estimate_in_splash(budget, model, context, limit);
        }
        let on_ssd_bytes = self.lookup_table_on_ssd(model);
        let mut weights = weights(model, on_ssd_bytes);
        let mut cache = self.cache(model, context);
        if let Some(projector) = self.projector {
            weights = weights + projector;
        }
        if let Some(draft) = &self.draft {
            weights = weights + draft.weights;
            cache = cache
                + layout_bytes(
                    draft.layout.as_ref(),
                    draft.cache_types,
                    context,
                    |window| self.window_cells(window, context),
                );
        }
        let working_space = weights.map(|bytes| (bytes / 20).max(MIN_WORKING_SPACE));
        let need = weights + cache + working_space;
        MemoryEstimate {
            context,
            weights,
            on_ssd_bytes,
            moved_to_ssd: 0,
            cache,
            working_space,
            need,
            limit,
            verdict: Verdict::new(need, limit),
        }
    }

    /// Splash does not need a certain amount: it takes what it may use, and reads the experts for which
    /// nothing is left from the SSD. So a model is never too big here. Either it is known to work, or
    /// nobody knows.
    fn estimate_in_splash(
        &self,
        budget: SplashBudget,
        model: &Model,
        context: u64,
        limit: MemoryLimit,
    ) -> MemoryEstimate {
        let table = self.lookup_table_on_ssd(model);
        let all = weights(model, table) + Estimate::about(in_splash::DRAFT);
        let working_space = Estimate::about(in_splash::WORKING_SPACE);
        // Only used when a long prompt comes, so the lower end is nothing.
        let cache = self.cache(model, context).high.map(|bytes| {
            let bytes = bytes / 1000 * in_splash::CACHE_PER_MILLE;
            bytes * in_splash::CONTEXTS + in_splash::STATE
        });
        let budget_bytes = budget.bytes(limit);
        let room = cache.map(|cache| budget_bytes.saturating_sub(cache + in_splash::WORKING_SPACE));
        let moved = all
            .high
            .zip(room)
            .map(|(all, room)| all.saturating_sub(room));
        let is_measured = splash::knows(model)
            && budget != SplashBudget::Unknown
            && moved
                .zip(all.high)
                .is_some_and(|(moved, all)| moved <= all / in_splash::LARGEST_PART);
        let (Some(cache), Some(moved), true) = (cache, moved, is_measured) else {
            return MemoryEstimate {
                context,
                weights: all,
                on_ssd_bytes: table,
                moved_to_ssd: 0,
                cache: Estimate::UNKNOWN,
                working_space: Estimate::UNKNOWN,
                need: Estimate::UNKNOWN,
                limit,
                verdict: Verdict::Unknown,
            };
        };
        let weights = all.map(|bytes| bytes.saturating_sub(moved));
        let cache = Estimate::at_most(cache);
        let need = weights + cache + working_space;
        MemoryEstimate {
            context,
            weights,
            on_ssd_bytes: table + moved,
            moved_to_ssd: moved,
            cache,
            working_space,
            need,
            limit,
            verdict: Verdict::new(need, limit),
        }
    }

    /// The same estimate for the window. Without a limit, only the verdict is missing.
    pub fn judge(&self, model: &Model, context: u64, limit: Option<MemoryLimit>) -> Judgement {
        let any_limit = MemoryLimit {
            bytes: u64::MAX,
            macos_default: false,
        };
        let estimate = self.estimate(model, context, limit.unwrap_or(any_limit));
        let verdict = match limit {
            Some(_) => estimate.verdict,
            None => Verdict::Unknown,
        };
        Judgement {
            weights: estimate.weights,
            on_ssd_bytes: estimate.on_ssd_bytes,
            moved_to_ssd: estimate.moved_to_ssd,
            cache: estimate.cache,
            working_space: estimate.working_space,
            need: estimate.need,
            limit,
            verdict,
            why_unknown: (verdict == Verdict::Unknown)
                .then(|| self.why_unknown(model, estimate.need, limit)),
        }
    }

    fn why_unknown(&self, model: &Model, need: Estimate, limit: Option<MemoryLimit>) -> WhyUnknown {
        if model.status != Status::Ready {
            WhyUnknown::ModelNotReady
        } else if !self.missing_files.is_empty() {
            WhyUnknown::MissingFiles(self.missing_files.clone())
        } else if need.high.is_some() {
            match limit {
                Some(_) => WhyUnknown::MaybeTooBig,
                None => WhyUnknown::NoLimit,
            }
        } else if self.splash.is_some() {
            WhyUnknown::NotMeasured
        } else if self.has_unknown_cache_type(model) {
            WhyUnknown::CacheType
        } else {
            WhyUnknown::MissingValues
        }
    }

    fn has_unknown_cache_type(&self, model: &Model) -> bool {
        let draft = self.draft.as_ref();
        let own = model.format == Format::Gguf && self.cache_types.is_none();
        own || draft.is_some_and(|draft| draft.cache_types.is_none())
    }

    fn lookup_table_on_ssd(&self, model: &Model) -> u64 {
        // Nothing is known about how Ollama treats such a table, so there it counts as loaded.
        let table = match (&model.gguf, model.source) {
            (Some(info), Source::LmStudio) => info.per_layer_token_embd_bytes.unwrap_or(0),
            _ => 0,
        };
        let stays = match self.lazy_mode {
            LazyMode::Auto => table > LAZY_TABLE_BYTES,
            LazyMode::On => true,
            LazyMode::Off => false,
        };
        if stays { table } else { 0 }
    }

    fn cache(&self, model: &Model, context: u64) -> Estimate {
        match model.format {
            Format::Gguf => {
                let layout = model.gguf.as_ref().and_then(gguf_layout);
                layout_bytes(layout.as_ref(), self.cache_types, context, |window| {
                    self.window_cells(window, context)
                })
            }
            // MLX calculates with 16-bit numbers, also in quantized models.
            Format::Mlx => {
                let layout = model.mlx.as_ref().and_then(mlx_layout);
                let types = Some((CacheType::F16, CacheType::F16));
                layout_bytes(layout.as_ref(), types, context, |window| {
                    window.saturating_add(MLX_BATCH)
                })
            }
        }
    }

    /// Tokens that llama.cpp keeps for a layer with a sliding window.
    fn window_cells(&self, window: u64, context: u64) -> u64 {
        if self.full_size_windows {
            return context;
        }
        let cells = window.saturating_add(self.batch);
        cells.checked_next_multiple_of(256).unwrap_or(cells)
    }
}

fn size_of(path: &Path) -> Estimate {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Estimate::about(metadata.len()),
        _ => Estimate::UNKNOWN,
    }
}

fn weights(model: &Model, on_ssd_bytes: u64) -> Estimate {
    let own = model.files.iter().map(|file| file.size_bytes);
    let mut bytes: u64 = own.sum();
    // Ollama models can share their weights. In LM Studio, only helper files are shared.
    if model.source == Source::Ollama {
        bytes += model.shared.iter().map(|file| file.size_bytes).sum::<u64>();
    }
    let bytes = bytes.saturating_sub(on_ssd_bytes);
    match model.status {
        Status::Ready => Estimate::about(bytes),
        // The rest is still missing, so this must never look like a small model.
        Status::Downloading | Status::Incomplete { .. } | Status::Unreadable { .. } => {
            Estimate::at_least(bytes)
        }
    }
}

/// Layers that all need the same amount of cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layers {
    count: u64,
    /// Numbers to store for each token
    keys: u64,
    values: u64,
    /// These layers forget everything older than this many tokens.
    window: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Layout {
    layers: Vec<Layers>,
    /// The layers may need less than calculated here, but not more.
    at_most: bool,
}

fn layout_bytes(
    layout: Option<&Layout>,
    cache_types: CacheTypes,
    context: u64,
    window_cells: impl Fn(u64) -> u64,
) -> Estimate {
    let bytes = |layout: &Layout| {
        let (key_type, value_type) = cache_types?;
        let mut total: u128 = 0;
        for layers in &layout.layers {
            let cells = layers
                .window
                .map_or(context, |window| window_cells(window).min(context));
            let keys = u128::from(layers.keys) * u128::from(key_type.0);
            let values = u128::from(layers.values) * u128::from(value_type.0);
            let one_layer = (keys + values).checked_mul(cells.into())?.div_ceil(32);
            total = total.checked_add(one_layer.checked_mul(layers.count.into())?)?;
        }
        u64::try_from(total).ok()
    };
    match layout {
        Some(layout) => match bytes(layout) {
            // A model without any cache has a state that this calculation does not know.
            Some(0) if context > 0 => Estimate::UNKNOWN,
            Some(bytes) if layout.at_most => Estimate::at_most(bytes),
            Some(bytes) => Estimate::about(bytes),
            None => Estimate::UNKNOWN,
        },
        None => Estimate::UNKNOWN,
    }
}

/// `None` if values are missing. The replacements for missing lengths and heads are not guesses,
/// the GGUF specification defines them.
fn gguf_layout(info: &GgufInfo) -> Option<Layout> {
    let attention = &info.attention;
    let blocks = info.block_count?;
    let head_length = || {
        attention
            .embedding_length?
            .checked_div(attention.head_count?)
    };
    let key_length = attention.key_length.or_else(head_length)?;
    let value_length = attention.value_length.or_else(head_length)?;
    let kv_heads = match &attention.head_count_kv {
        Some(heads) => heads.clone(),
        None => PerLayer::Same(attention.head_count?),
    };
    if let PerLayer::Each(heads) = &kv_heads
        && heads.len() as u64 != blocks
    {
        return None;
    }
    let layers = |count: u64, heads: u64| {
        Some(Layers {
            count,
            keys: heads.checked_mul(key_length)?,
            values: heads.checked_mul(value_length)?,
            window: None,
        })
    };

    if let Some(interval) = attention.full_attention_interval {
        let (heads, same) = match kv_heads {
            PerLayer::Same(heads) => (heads, true),
            // It is not said which of the layers use full attention.
            PerLayer::Each(heads) => (heads.into_iter().max()?, false),
        };
        return Some(Layout {
            layers: vec![layers(blocks.checked_div(interval)?, heads)?],
            at_most: !same || attention.sliding_window.is_some(),
        });
    }

    let window = attention.sliding_window.filter(|&window| window > 0);
    let pattern = attention
        .sliding_window_pattern
        .as_ref()
        .filter(|pattern| window.is_some() && pattern.len() as u64 == blocks);
    let layers = match (kv_heads, pattern) {
        (PerLayer::Same(heads), None) => vec![layers(blocks, heads)?],
        (PerLayer::Each(heads), None) => heads
            .into_iter()
            .map(|heads| layers(1, heads))
            .collect::<Option<_>>()?,
        (kv_heads, Some(pattern)) => {
            let key_length_swa = attention.key_length_swa.unwrap_or(key_length);
            let value_length_swa = attention.value_length_swa.unwrap_or(value_length);
            let one_layer = |(index, &slides): (usize, &bool)| {
                let heads = match &kv_heads {
                    PerLayer::Same(heads) => *heads,
                    PerLayer::Each(heads) => *heads.get(index)?,
                };
                if !slides {
                    return layers(1, heads);
                }
                Some(Layers {
                    count: 1,
                    keys: heads.checked_mul(key_length_swa)?,
                    values: heads.checked_mul(value_length_swa)?,
                    window,
                })
            };
            pattern
                .iter()
                .enumerate()
                .map(one_layer)
                .collect::<Option<_>>()?
        }
    };
    Some(Layout {
        layers,
        // Without a pattern, all layers count as if they had no window. And with one, some
        // models share the cache between layers.
        at_most: window.is_some(),
    })
}

/// A draft model only needs a cache for the blocks it really contains. `mtp` files repeat the
/// values of the main model, although they have one block with full attention.
fn draft_layout(info: &GgufInfo) -> Option<Layout> {
    if info.split.as_ref().is_some_and(|split| split.count > 1) {
        return None;
    }
    let mut info = info.clone();
    info.attention.full_attention_interval = None;
    if info.blocks_in_file < info.block_count? {
        info.block_count = Some(info.blocks_in_file);
        info.attention.sliding_window_pattern = None;
        if let Some(PerLayer::Each(heads)) = info.attention.head_count_kv {
            info.attention.head_count_kv = Some(PerLayer::Same(heads.into_iter().max()?));
        }
    }
    let layout = gguf_layout(&info)?;
    Some(Layout {
        at_most: true,
        ..layout
    })
}

/// The replacements for missing values are those of the Transformers library, which defines
/// config.json.
fn mlx_layout(config: &MlxLayout) -> Option<Layout> {
    if config.compressed_cache {
        return None;
    }
    let count = config.layers?;
    let head_length = match config.head_length {
        Some(length) => length,
        None => config.hidden_size?.checked_div(config.heads?)?,
    };
    let kv_heads = config.kv_heads.or(config.heads)?;
    let numbers = kv_heads.checked_mul(head_length)?;
    let global_numbers = config
        .global_kv_heads
        .unwrap_or(kv_heads)
        .checked_mul(config.global_head_length.unwrap_or(head_length))?;
    let layers = |count: u64, numbers: u64, window: Option<u64>| Layers {
        count,
        keys: numbers,
        values: numbers,
        window,
    };

    let largest = numbers.max(global_numbers);
    match &config.layer_types {
        Some(types) if types.len() as u64 == count => Some(Layout {
            layers: types
                .iter()
                .filter_map(|layer_type| match layer_type {
                    LayerType::Full => Some(layers(1, global_numbers, None)),
                    LayerType::Sliding => Some(layers(1, numbers, config.sliding_window)),
                    LayerType::Linear => None,
                    LayerType::Other => Some(layers(1, largest, None)),
                })
                .collect(),
            at_most: types
                .iter()
                .any(|layer_type| matches!(layer_type, LayerType::Sliding | LayerType::Other)),
        }),
        // The config does not say what kind of layers these are. Full attention needs the most.
        _ => Some(Layout {
            layers: vec![layers(count, largest, None)],
            at_most: true,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::Attention;
    use crate::gguf::testing::GgufBuilder;
    use crate::model::{Missing, ModelFile, SharedFile};

    const GB: u64 = 1_000_000_000;
    const RAM: u64 = 24 << 30;

    fn limit() -> MemoryLimit {
        MemoryLimit::new(20_480, RAM)
    }

    fn model(format: Format, sizes: &[u64]) -> Model {
        let file = |&size_bytes: &u64| ModelFile {
            path: "file".into(),
            size_bytes,
            also_used_by: Vec::new(),
        };
        Model {
            id: "test".into(),
            name: "test".into(),
            source: Source::LmStudio,
            format,
            files: sizes.iter().map(file).collect(),
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: 0,
            quantization: None,
            architecture: None,
            max_context: None,
            status: Status::Ready,
            lms_key: None,
            gguf: None,
            mlx: None,
        }
    }

    fn header(blocks: u64, attention: Attention) -> GgufInfo {
        GgufInfo {
            version: 3,
            architecture: Some("test".into()),
            name: None,
            kind: None,
            size_label: None,
            quantization: None,
            context_length: None,
            block_count: Some(blocks),
            attention,
            expert_count: None,
            split: None,
            tensor_count: 100,
            blocks_in_file: blocks,
            per_layer_token_embd_bytes: None,
        }
    }

    fn gguf(sizes: &[u64], blocks: u64, attention: Attention) -> Model {
        Model {
            gguf: Some(header(blocks, attention)),
            ..model(Format::Gguf, sizes)
        }
    }

    fn hybrid(kv_heads: u64) -> Attention {
        Attention {
            head_count_kv: Some(PerLayer::Same(kv_heads)),
            key_length: Some(256),
            value_length: Some(256),
            full_attention_interval: Some(4),
            ..Attention::default()
        }
    }

    fn qwen4() -> Model {
        let mut model = gguf(&[17_214_963_808, 11_520_258_240], 41, hybrid(2));
        let info = model.gguf.as_mut().unwrap();
        info.per_layer_token_embd_bytes = Some(11_520_258_048);
        model
    }

    fn qwen38() -> Model {
        gguf(&[14_252_845_984], 65, hybrid(4))
    }

    /// gemma-4-12B: every sixth layer has full attention and fewer heads.
    fn gemma() -> Attention {
        let full = |layer: usize| layer % 6 == 5;
        Attention {
            head_count_kv: Some(PerLayer::Each(
                (0..48)
                    .map(|layer| if full(layer) { 1 } else { 8 })
                    .collect(),
            )),
            key_length: Some(512),
            value_length: Some(512),
            sliding_window: Some(1024),
            sliding_window_pattern: Some((0..48).map(|layer| !full(layer)).collect()),
            key_length_swa: Some(256),
            value_length_swa: Some(256),
            ..Attention::default()
        }
    }

    fn mlx(size: u64, layout: MlxLayout) -> Model {
        Model {
            mlx: Some(layout),
            ..model(Format::Mlx, &[size])
        }
    }

    fn flags(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    fn estimate(model: &Model) -> MemoryEstimate {
        Setup::default().estimate(model, DEFAULT_CONTEXT, limit())
    }

    fn with_flags(model: &Model, text: &str) -> MemoryEstimate {
        Setup::from_flags(&flags(text)).estimate(model, DEFAULT_CONTEXT, limit())
    }

    #[test]
    fn contexts_to_choose_from() {
        let choices = |max_context| {
            context_choices(&Model {
                max_context,
                ..model(Format::Gguf, &[])
            })
        };
        assert_eq!(choices(None), [32_768, 65_536, 131_072, 262_144]);
        assert_eq!(choices(Some(131_072)), [32_768, 65_536, 131_072]);
        assert_eq!(choices(Some(40_960)), [32_768, 40_960]);
        assert_eq!(choices(Some(8_192)), [8_192]);
        assert_eq!(
            choices(Some(1_048_576)),
            [32_768, 65_536, 131_072, 262_144, 1_048_576]
        );
        for max_context in [None, Some(0), Some(8_192), Some(40_960), Some(1_048_576)] {
            let model = Model {
                max_context,
                ..model(Format::Gguf, &[])
            };
            assert!(context_choices(&model).contains(&default_context(&model)));
        }
    }

    fn in_splash(size: u64, text: &str) -> MemoryEstimate {
        let mut model = qwen4();
        model.architecture = Some("qwen4exp".to_owned());
        model.files[0].size_bytes = size;
        let runner = Runner::Splash {
            file: "file".into(),
        };
        let flags: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        Setup::of(&runner, &flags).estimate(&model, DEFAULT_CONTEXT, limit())
    }

    #[test]
    fn splash_takes_what_it_gets() {
        // What Splash itself has said about this file (06-01), in bytes
        let (planned, budget) = (16_851_575_824, 20_401_094_656);
        let measured = in_splash(17_214_963_808, "");
        let weights = measured.weights.high().unwrap();
        assert!(weights.abs_diff(planned) < GB / 100, "{weights}");
        // Without the cache, as it was measured: 18.0 to 18.7 GB
        assert!(measured.need.low().abs_diff(18_690_420_056) < GB / 100);
        assert!(measured.need.high().unwrap().abs_diff(budget) < GB / 100);
        assert_eq!(measured.verdict, Verdict::Tight);
        // 625 of 10,240 experts with about 1.4 MB each were on the SSD.
        assert!((7 * GB / 10..GB).contains(&measured.moved_to_ssd));
        let table = measured.on_ssd_bytes - measured.moved_to_ssd;
        assert_eq!(table, 11_520_258_048);

        // `UD-Q4_K_M`, which the makers of Splash have run with this much memory
        let larger = in_splash(23_700_000_000, "");
        assert_eq!(larger.verdict, Verdict::Tight);
        assert!(larger.moved_to_ssd > 7 * GB);
        // With little left in memory, nobody has tried it.
        let huge = in_splash(40_000_000_000, "");
        assert_eq!(
            (huge.verdict, huge.need, huge.moved_to_ssd),
            (Verdict::Unknown, Estimate::UNKNOWN, 0)
        );
        // Everything has room.
        let small = in_splash(12_000_000_000, "");
        assert_eq!((small.verdict, small.moved_to_ssd), (Verdict::Fits, 0));
    }

    #[test]
    fn splash_with_flags() {
        let all = in_splash(17_214_963_808, "");
        let less = in_splash(17_214_963_808, "--idle-release 30m --max-memory 16G");
        assert_eq!(less.need.high(), Some(16 << 30));
        assert!(less.moved_to_ssd > all.moved_to_ssd + 3 * GB);
        assert_eq!(in_splash(17_214_963_808, "--max-memory=16G"), less);
        // Splash itself never takes more than the GPU may use.
        for same in [
            "--max-memory auto",
            "--max-memory 30G",
            "--max-memory 24576M",
        ] {
            assert_eq!(in_splash(17_214_963_808, same), all, "{same}");
        }
        for unknown in [
            "--max-memory",
            "--max-memory lots",
            "--kv-format bf16",
            "--max-memory 8G",
        ] {
            let estimate = in_splash(17_214_963_808, unknown);
            assert_eq!(estimate.need, Estimate::UNKNOWN, "{unknown}");
        }

        let runner = Runner::Splash {
            file: "file".into(),
        };
        let why = |model: &Model| {
            let judgement = Setup::of(&runner, &[]).judge(model, DEFAULT_CONTEXT, Some(limit()));
            judgement.why_unknown
        };
        // Nobody knows anything about another architecture.
        assert_eq!(why(&qwen4()), Some(WhyUnknown::NotMeasured));
    }

    #[test]
    fn qwen4_without_the_lookup_table() {
        let result = estimate(&qwen4());
        // The second file has 192 bytes besides the table.
        assert_eq!(result.weights, Estimate::about(17_214_964_000));
        assert_eq!(result.on_ssd_bytes, 11_520_258_048);
        assert_eq!(result.cache, Estimate::about(1_342_177_280));
        assert_eq!(result.working_space, Estimate::about(860_748_200));
        assert_eq!(result.need, Estimate::about(19_417_889_480));
        assert_eq!(result.limit.bytes, 21_474_836_480);
        assert_eq!(result.verdict, Verdict::Tight);
    }

    #[test]
    fn other_models_of_this_mac() {
        let qwen36 = estimate(&gguf(&[17_730_509_792], 40, hybrid(2)));
        assert_eq!(qwen36.need, Estimate::about(19_959_212_561));
        assert_eq!(qwen36.verdict, Verdict::Tight);

        let qwen35 = estimate(&gguf(&[5_627_044_256], 32, hybrid(4)));
        assert_eq!(qwen35.cache, Estimate::about(2_147_483_648));
        assert_eq!(qwen35.working_space, Estimate::about(500_000_000));
        assert_eq!(qwen35.need, Estimate::about(8_274_527_904));
        assert_eq!(qwen35.verdict, Verdict::Fits);
    }

    #[test]
    fn a_too_big_model_needs_no_known_layers() {
        let result = estimate(&model(Format::Mlx, &[32 * GB]));
        assert_eq!(result.cache, Estimate::UNKNOWN);
        assert_eq!(result.need.kind(), EstimateKind::AtLeast(33_600_000_000));
        assert_eq!(result.verdict, Verdict::TooBig);
    }

    #[test]
    fn limits() {
        assert_eq!(
            MemoryLimit::new(0, RAM),
            MemoryLimit {
                bytes: 16 << 30,
                macos_default: true
            }
        );
        assert_eq!(limit().bytes, 20 << 30);
        assert!(!limit().macos_default);
        // No limit can be larger than the memory.
        assert_eq!(MemoryLimit::new(u64::MAX, RAM).bytes, RAM);
        assert_eq!(MemoryLimit::new(100_000, RAM).bytes, RAM);
    }

    #[test]
    fn verdict_at_the_borders() {
        let limit = MemoryLimit {
            bytes: 1000,
            macos_default: false,
        };
        let verdict = |need| Verdict::new(need, limit);
        assert_eq!(verdict(Estimate::about(800)), Verdict::Fits);
        assert_eq!(verdict(Estimate::about(801)), Verdict::Tight);
        assert_eq!(verdict(Estimate::about(1000)), Verdict::Tight);
        assert_eq!(verdict(Estimate::about(1001)), Verdict::TooBig);
        assert_eq!(verdict(Estimate::at_most(800)), Verdict::Fits);
        assert_eq!(verdict(Estimate::at_most(1000)), Verdict::Tight);
        // It may still fit, so neither answer would be true.
        assert_eq!(verdict(Estimate::at_most(1001)), Verdict::Unknown);
        assert_eq!(verdict(Estimate::at_least(1)), Verdict::Unknown);
        assert_eq!(verdict(Estimate::at_least(1001)), Verdict::TooBig);
        assert_eq!(verdict(Estimate::UNKNOWN), Verdict::Unknown);
    }

    #[test]
    fn context_and_cache_types() {
        let setup = Setup::default();
        let cache = |context| setup.estimate(&qwen4(), context, limit()).cache;
        assert_eq!(cache(32_768), Estimate::about(671_088_640));
        assert_eq!(cache(131_072), Estimate::about(2_684_354_560));
        assert_eq!(cache(0), Estimate::about(0));
        assert_eq!(cache(u64::MAX), Estimate::UNKNOWN);

        let f16 = 4_294_967_296;
        assert_eq!(estimate(&qwen38()).cache, Estimate::about(f16));
        let q8 = with_flags(&qwen38(), "-fa on --cache-type-k q8_0 --cache-type-v q8_0");
        assert_eq!(q8.cache, Estimate::about(2_281_701_376));
        let q4 = with_flags(&qwen38(), "-ctk q4_0 -ctv q4_0");
        assert_eq!(q4.cache, Estimate::about(1_207_959_552));
        // Only the keys, and the last value counts.
        let mixed = with_flags(&qwen38(), "-ctk f32 -ctk q8_0");
        assert_eq!(mixed.cache, Estimate::about((f16 + 2_281_701_376) / 2));
        let unknown = with_flags(&qwen38(), "-ctk q9_9");
        assert_eq!(unknown.cache, Estimate::UNKNOWN);
    }

    #[test]
    fn default_context_respects_the_model() {
        let with_max = |max_context| Model {
            max_context,
            ..model(Format::Gguf, &[1])
        };
        assert_eq!(default_context(&with_max(None)), 65_536);
        assert_eq!(default_context(&with_max(Some(262_144))), 65_536);
        assert_eq!(default_context(&with_max(Some(8192))), 8192);
    }

    #[test]
    fn lookup_table_only_stays_on_the_ssd_if_it_is_large() {
        // gemma-4-E4B has a table of 2.3 GB.
        let mut small = qwen4();
        small.gguf.as_mut().unwrap().per_layer_token_embd_bytes = Some(4 << 30);
        assert_eq!(estimate(&small).on_ssd_bytes, 0);
        assert_eq!(estimate(&small).weights, Estimate::about(28_735_222_048));
        assert_eq!(estimate(&small).verdict, Verdict::TooBig);

        assert_eq!(with_flags(&qwen4(), "--lazy-mode off").on_ssd_bytes, 0);
        assert_eq!(with_flags(&small, "-lzm on").on_ssd_bytes, 4 << 30);
        let ollama = Model {
            source: Source::Ollama,
            ..qwen4()
        };
        assert_eq!(estimate(&ollama).on_ssd_bytes, 0);
    }

    #[test]
    fn draft_model_and_projector_from_the_flags_are_loaded_too() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).display().to_string();
        let file = GgufBuilder::new()
            .string("general.architecture", "qwen35")
            .number("qwen35.block_count", 65)
            .number("qwen35.full_attention_interval", 4)
            .number("qwen35.attention.head_count_kv", 4)
            .number("qwen35.attention.key_length", 256)
            .number("qwen35.attention.value_length", 256)
            .tensor("blk.64.attn_k.weight", 1000)
            .build();
        fs::write(path("mtp.gguf"), &file).unwrap();
        fs::write(path("mmproj.gguf"), [0; 500]).unwrap();

        let main = Estimate::about(14_252_845_984);
        let result = with_flags(&qwen38(), &format!("-md {}", path("mtp.gguf")));
        assert_eq!(result.weights, main + Estimate::about(file.len() as u64));
        // One block in 16-bit numbers, not a quarter of 65 blocks
        let draft_cache = Estimate::at_most(268_435_456);
        assert_eq!(result.cache, estimate(&qwen38()).cache + draft_cache);
        assert!(matches!(result.need.kind(), EstimateKind::AtMost(_)));

        let result = with_flags(&qwen38(), &format!("--mmproj {}", path("mmproj.gguf")));
        assert_eq!(result.weights, main + Estimate::about(500));
        assert_eq!(result.cache, estimate(&qwen38()).cache);

        for missing in ["--model-draft", "-mm"] {
            let result = with_flags(&qwen38(), &format!("{missing} {}", path("missing.gguf")));
            assert_eq!(result.weights.kind(), EstimateKind::AtLeast(14_252_845_984));
            assert_eq!(result.verdict, Verdict::Unknown, "{missing}");
        }
    }

    #[test]
    fn sliding_windows_give_an_upper_bound() {
        let size = 7_381_384_864;
        let result = estimate(&gguf(&[size], 48, gemma()));
        // 8 layers with the whole context, 40 with 1024 + 512 tokens
        let bytes = 8 * 134_217_728 + 40 * 12_582_912;
        assert_eq!(result.cache, Estimate::at_most(bytes));
        assert_eq!(result.verdict, Verdict::Fits);

        // A short context is smaller than the window.
        let short = Setup::default().estimate(&gguf(&[size], 48, gemma()), 256, limit());
        assert_eq!(short.cache, Estimate::at_most(256 * (8 * 2048 + 40 * 8192)));

        let full = with_flags(&gguf(&[size], 48, gemma()), "--swa-full");
        let all_full = 65_536 * (8 * 2048 + 40 * 8192);
        assert_eq!(full.cache, Estimate::at_most(all_full));
        let batch = with_flags(&gguf(&[size], 48, gemma()), "-ub 1000");
        let bytes = 8 * 134_217_728 + 40 * 8192 * 2048;
        assert_eq!(batch.cache, Estimate::at_most(bytes));

        // Nobody knows which layers have a window: the bound is too high for a verdict.
        let unclear = Attention {
            sliding_window_pattern: None,
            ..gemma()
        };
        let result = estimate(&gguf(&[size], 48, unclear));
        let all_long = 65_536 * 2 * 2 * 512 * (8 + 40 * 8);
        assert_eq!(result.cache, Estimate::at_most(all_long));
        assert_eq!(result.verdict, Verdict::Unknown);
    }

    #[test]
    fn missing_or_impossible_values_are_unknown() {
        let unknown = |blocks: u64, attention: Attention| {
            let result = estimate(&gguf(&[GB], blocks, attention));
            assert_eq!(result.cache, Estimate::UNKNOWN);
            assert_eq!(result.need.kind(), EstimateKind::AtLeast(1_500_000_000));
            assert_eq!(result.verdict, Verdict::Unknown);
        };
        unknown(40, Attention::default());
        unknown(u64::MAX, hybrid(u64::MAX));
        unknown(u64::MAX, hybrid(2));
        unknown(0, hybrid(2));
        // No layer with attention, such as Mamba
        unknown(40, hybrid(0));
        let zero_interval = Attention {
            full_attention_interval: Some(0),
            ..hybrid(2)
        };
        unknown(40, zero_interval);
        let wrong_count = Attention {
            head_count_kv: Some(PerLayer::Each(vec![8; 47])),
            ..gemma()
        };
        unknown(48, wrong_count);
        assert_eq!(
            estimate(&model(Format::Gguf, &[GB])).verdict,
            Verdict::Unknown
        );
    }

    #[test]
    fn defaults_of_the_gguf_specification() {
        // Older models give neither key length nor heads for keys and values.
        let attention = Attention {
            embedding_length: Some(4096),
            head_count: Some(32),
            ..Attention::default()
        };
        let result = estimate(&gguf(&[GB], 32, attention));
        assert_eq!(result.cache, Estimate::about(32 * 2 * 4096 * 2 * 65_536));
    }

    #[test]
    fn mlx_layers() {
        // Qwen3-VL-8B has no list of layers.
        let qwen3_vl = MlxLayout {
            layers: Some(36),
            hidden_size: Some(4096),
            heads: Some(32),
            kv_heads: Some(8),
            head_length: Some(128),
            ..MlxLayout::default()
        };
        let result = estimate(&mlx(5_776_636_403, qwen3_vl.clone()));
        assert_eq!(result.cache, Estimate::at_most(9_663_676_416));
        assert_eq!(result.verdict, Verdict::Fits);

        let types = |types: &[(LayerType, usize)]| {
            let types = types.iter().map(|&(kind, count)| vec![kind; count]);
            Some(types.collect::<Vec<_>>().concat())
        };
        let gemma = MlxLayout {
            layers: Some(30),
            hidden_size: Some(2816),
            heads: Some(16),
            kv_heads: Some(8),
            head_length: Some(256),
            global_kv_heads: Some(2),
            global_head_length: Some(512),
            sliding_window: Some(1024),
            layer_types: types(&[(LayerType::Sliding, 25), (LayerType::Full, 5)]),
            compressed_cache: false,
        };
        let result = estimate(&mlx(15_641_259_285, gemma.clone()));
        let bytes = 5 * 4096 * 65_536 + 25 * 8192 * (1024 + 2048);
        assert_eq!(result.cache, Estimate::at_most(bytes));
        assert_eq!(result.verdict, Verdict::Tight);

        // Linear layers need no cache. Unknown ones count as full attention.
        let mixed = |other| MlxLayout {
            layers: Some(4),
            layer_types: types(&[(other, 3), (LayerType::Full, 1)]),
            ..qwen3_vl.clone()
        };
        let one_layer = 268_435_456;
        let cache = |layout| estimate(&mlx(GB, layout)).cache;
        assert_eq!(cache(mixed(LayerType::Linear)), Estimate::about(one_layer));
        assert_eq!(
            cache(mixed(LayerType::Other)),
            Estimate::at_most(4 * one_layer)
        );

        let compressed = MlxLayout {
            compressed_cache: true,
            ..qwen3_vl.clone()
        };
        assert_eq!(cache(compressed), Estimate::UNKNOWN);
        assert_eq!(cache(MlxLayout::default()), Estimate::UNKNOWN);
        let wrong_count = MlxLayout {
            layers: Some(31),
            ..gemma
        };
        assert_eq!(cache(wrong_count), Estimate::at_most(31 * 8192 * 65_536));
    }

    #[test]
    fn incomplete_models_never_fit() {
        let statuses = [
            Status::Downloading,
            Status::Incomplete {
                missing: vec![Missing::Weights],
            },
            Status::Unreadable {
                file: "file".into(),
                error: String::new(),
            },
        ];
        for status in statuses {
            let small = Model {
                status: status.clone(),
                ..gguf(&[150_000], 32, hybrid(4))
            };
            assert_eq!(estimate(&small).verdict, Verdict::Unknown, "{status:?}");
            // What is there is already too much.
            let big = Model {
                status,
                ..gguf(&[30 * GB], 32, hybrid(4))
            };
            assert_eq!(estimate(&big).verdict, Verdict::TooBig);
        }
    }

    #[test]
    fn shared_weights_count_in_ollama_but_not_shared_helpers() {
        let shared = |source| Model {
            source,
            shared: vec![SharedFile {
                path: "blob".into(),
                size_bytes: 7 * GB,
                owner: "other".into(),
            }],
            ..model(Format::Gguf, &[1000])
        };
        let weights = |source| estimate(&shared(source)).weights;
        assert_eq!(weights(Source::Ollama), Estimate::about(7 * GB + 1000));
        assert_eq!(weights(Source::LmStudio), Estimate::about(1000));
    }

    #[test]
    fn this_mac_has_a_limit() {
        let limit = MemoryLimit::read().unwrap();
        assert!(limit.bytes > GB);
    }
}
