//! One entry of the model list, the same for every source and format.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gguf::GgufInfo;
use crate::mlx::MlxLayout;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    LmStudio,
    Ollama,
}

impl Source {
    pub const ALL: [Self; 2] = [Self::LmStudio, Self::Ollama];

    /// The name of the program, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::LmStudio => "LM Studio",
            Self::Ollama => "Ollama",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Gguf,
    Mlx,
}

impl Format {
    pub const ALL: [Self; 2] = [Self::Gguf, Self::Mlx];

    /// The same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Self::Gguf => "GGUF",
            Self::Mlx => "MLX",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Ids of other models that need this file too. If there are any, deleting the model it
    /// belongs to must leave the file where it is; the next scan gives it to one of them.
    pub also_used_by: Vec<String>,
}

/// A file this model needs but that belongs to another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedFile {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Id of the model whose `files` or `helpers` contain it
    pub owner: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HelperKind {
    /// Lets the model read images or sound (`mmproj`).
    Projector,
    /// Predicts tokens for speculative decoding (`mtp`, `dflash`, `dspark`).
    Draft,
    /// Any other GGUF file that is not a model, such as a LoRA adapter or an importance matrix
    Other,
    /// Texts and settings such as README.md or config.json next to GGUF files
    Companion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Helper {
    pub kind: HelperKind,
    pub downloading: bool,
    #[serde(flatten)]
    pub file: ModelFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// Numbers of the missing files, starting at 1 like in the file names
    Parts {
        numbers: Vec<u32>,
        of: u32,
    },
    Weights,
    Config,
    Tokenizer,
    /// Ollama data files that are missing or have the wrong size
    Blobs {
        count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Ready,
    /// There are files of an unfinished download. It may be running or have been cancelled.
    Downloading,
    Incomplete {
        missing: Vec<Missing>,
    },
    Unreadable {
        file: PathBuf,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    /// Source and relative path, so it stays the same between scans, also while files are missing.
    pub id: String,
    pub name: String,
    pub source: Source,
    pub format: Format,
    /// The files of the model itself. For GGUF the first one is the file to start.
    pub files: Vec<ModelFile>,
    pub helpers: Vec<Helper>,
    pub shared: Vec<SharedFile>,
    /// Size of `files` and `helpers`. Each file on disk counts for exactly one model.
    pub size_bytes: u64,
    pub quantization: Option<String>,
    pub architecture: Option<String>,
    pub max_context: Option<u64>,
    pub status: Status,
    /// Name for `lms load`, if the manifests of LM Studio give one that means only this model.
    pub lms_key: Option<String>,
    /// Header of a GGUF model, for the memory estimate
    pub gguf: Option<GgufInfo>,
    /// The same purpose for an MLX model, from its config.json
    pub mlx: Option<MlxLayout>,
}

impl Model {
    /// Everything the model needs, including files that belong to other models.
    pub fn total_bytes(&self) -> u64 {
        self.size_bytes + self.shared.iter().map(|file| file.size_bytes).sum::<u64>()
    }

    /// Without the helpers. Those can come and go, or pass to another model of the same folder.
    pub fn file_bytes(&self) -> u64 {
        self.files.iter().map(|file| file.size_bytes).sum()
    }

    /// Whether this version of the app can start it. Ollama models are only listed.
    pub fn can_start(&self) -> bool {
        self.source == Source::LmStudio && self.status == Status::Ready
    }

    /// What to show in the Finder: the file to start, or the folder of an MLX model, which is
    /// loaded as a whole.
    pub fn location(&self) -> Option<&Path> {
        let mut paths = self.files.iter().map(|file| file.path.as_path());
        match (self.source, self.format) {
            // Files of the model can also be in folders below its own.
            (Source::LmStudio, Format::Mlx) => paths
                .filter_map(Path::parent)
                .min_by_key(|folder| folder.components().count()),
            _ => paths.next(),
        }
    }

    /// All files that belong to this model.
    pub fn owned_files(&self) -> impl Iterator<Item = &ModelFile> {
        let helpers = self.helpers.iter().map(|helper| &helper.file);
        self.files.iter().chain(helpers)
    }
}
