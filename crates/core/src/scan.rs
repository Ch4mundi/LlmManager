//! Finds every model on disk. Only reads: no file is written, moved or locked.
//!
//! The most important rule: **each file belongs to exactly one model or is listed as
//! unassigned.** Models are deleted based on this list, so a file must never be claimed twice or
//! disappear silently. Within one repo folder (`<publisher>/<repo>`):
//!
//! - Each GGUF file is its own model, except that `-0000N-of-0000M` files together are one.
//!   Two quantizations are therefore two models.
//! - Each folder with safetensors files is one MLX model, because such a folder has one
//!   `config.json` and is loaded as a whole. A folder with only a `config.json` is an incomplete
//!   MLX model, unless the repo has other models.
//! - Helper GGUF files (mmproj, mtp and so on) are used by the models whose name is the same
//!   without quantization: `mmproj-X-f16.gguf` by `X-Q4_K_M.gguf` and `X-Q8_0.gguf`. If no name
//!   matches, as with `mmproj-F16.gguf`, every GGUF model of the repo may need it.
//! - If several models use a helper, it belongs to the first one in the same folder, else to the
//!   first one by id. The others are listed in `also_used_by`, so it is not deleted too early.
//! - Known texts and settings (README.md, config.json) follow the same rule, or belong to the
//!   MLX model whose folder they are in.
//! - Everything else, for example `pytorch_model.bin`, stays unassigned. So do helpers without
//!   any model. Only the `.DS_Store` files of Finder are left out if they belong to no model.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::gguf::{self, GgufError, GgufInfo};
use crate::mlx::{self, JsonError, MlxConfig, read_json};
use crate::model::{
    Format, Helper, HelperKind, Missing, Model, ModelFile, SharedFile, Source, Status,
};
use crate::ollama;
use crate::paths::Paths;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Scan {
    /// Sorted by id
    pub models: Vec<Model>,
    /// Files that belong to no model. They may still be important to the user.
    pub unassigned: Vec<UnassignedFile>,
    pub problems: Vec<Problem>,
    /// Size of all files in the model folders: the sum of all models and unassigned files.
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnassignedFile {
    pub path: PathBuf,
    pub size_bytes: u64,
}

/// Something the scan could not look at. It never stops the scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "problem", rename_all = "snake_case")]
pub enum Problem {
    UnreadableFolder {
        path: PathBuf,
        error: String,
    },
    UnreadableFile {
        path: PathBuf,
        error: String,
    },
    /// A symbolic link or special file. Links are not followed, because the same model could then
    /// appear twice and the target may be outside the model folders.
    Ignored {
        path: PathBuf,
    },
}

impl Scan {
    /// Lists a file that belongs to no model.
    pub(crate) fn leave_over(&mut self, path: PathBuf, size_bytes: u64) {
        // Finder leaves one in every folder somebody has looked at. Nobody can do anything with it.
        if path.file_name().is_some_and(|name| name == ".DS_Store") {
            self.total_bytes -= size_bytes;
        } else {
            self.unassigned.push(UnassignedFile { path, size_bytes });
        }
    }
}

pub fn scan(paths: &Paths) -> Scan {
    let mut scan = Scan::default();
    scan_lmstudio(paths, &mut scan);
    ollama::scan(&paths.ollama_models, &mut scan);
    scan.models.sort_by(|a, b| a.id.cmp(&b.id));
    scan.unassigned.sort_by(|a, b| a.path.cmp(&b.path));
    scan
}

/// All regular files below `root` with their size, by relative path. A missing folder is empty.
pub(crate) fn walk(root: &Path, problems: &mut Vec<Problem>) -> BTreeMap<PathBuf, u64> {
    let mut files = BTreeMap::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let unreadable = |error: io::Error| Problem::UnreadableFolder {
            path: root.join(&folder),
            error: error.to_string(),
        };
        let entries = match fs::read_dir(root.join(&folder)) {
            Ok(entries) => entries,
            // Not there at all, or removed since the parent folder was read
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => {
                problems.push(unreadable(error));
                continue;
            }
        };
        for entry in entries {
            // Neither `file_type` nor `metadata` follows symbolic links.
            let (entry, file_type) = match entry.and_then(|entry| {
                let file_type = entry.file_type()?;
                Ok((entry, file_type))
            }) {
                Ok(found) => found,
                Err(error) => {
                    problems.push(unreadable(error));
                    continue;
                }
            };
            let relative = folder.join(entry.file_name());
            if file_type.is_dir() {
                folders.push(relative);
            } else if !file_type.is_file() {
                problems.push(Problem::Ignored { path: entry.path() });
            } else {
                match entry.metadata() {
                    Ok(metadata) => {
                        files.insert(relative, metadata.len());
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => problems.push(Problem::UnreadableFile {
                        path: entry.path(),
                        error: error.to_string(),
                    }),
                }
            }
        }
    }
    files
}

/// A file in the LM Studio folder, or one that may be loaded into it. `name` is the name it has, or
/// will have after its download.
pub(crate) struct Found {
    pub path: PathBuf,
    pub size_bytes: u64,
    folder: PathBuf,
    name: String,
    partial: bool,
}

impl Found {
    pub fn new(path: PathBuf, size_bytes: u64) -> Self {
        let folder = path.parent().map(Path::to_owned).unwrap_or_default();
        let on_disk = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = finished_name(&on_disk).to_owned();
        Self {
            partial: name != on_disk,
            path,
            size_bytes,
            folder,
            name,
        }
    }

    fn into_model_file(self, root: &Path) -> ModelFile {
        ModelFile {
            path: root.join(self.path),
            size_bytes: self.size_bytes,
            also_used_by: Vec::new(),
        }
    }
}

/// Removes what LM Studio and aria2 add to the name of an unfinished download. A control file
/// `X.gguf.aria2` therefore counts as an unfinished part of `X.gguf`.
pub(crate) fn finished_name(name: &str) -> &str {
    let rest = name.strip_suffix(".aria2").unwrap_or(name);
    let rest = rest.strip_suffix(".part").unwrap_or(rest);
    let rest = rest.strip_prefix("downloading_").unwrap_or(rest);
    if rest.is_empty() { name } else { rest }
}

/// The name without `extension`, if it has this extension in upper or lower case.
pub(crate) fn stem<'a>(name: &'a str, extension: &str) -> Option<&'a str> {
    let (stem, found) = name.rsplit_once('.')?;
    found.eq_ignore_ascii_case(extension).then_some(stem)
}

/// Divides `model-00001-of-00003` into `model`, 1 and 3.
pub(crate) fn split_name(stem: &str) -> Option<(&str, u32, u32)> {
    let number = |digits: &str| {
        let valid = digits.len() == 5 && digits.bytes().all(|byte| byte.is_ascii_digit());
        valid.then(|| digits.parse::<u32>().ok()).flatten()
    };
    let (rest, count) = stem.rsplit_once("-of-")?;
    let (base, part) = rest.rsplit_once('-')?;
    let (part, count) = (number(part)?, number(count)?);
    (1..=count).contains(&part).then_some((base, part, count))
}

/// A model with what is needed to find its helper files.
pub(crate) struct Entry {
    folder: PathBuf,
    /// Lower case, without quantization
    base_name: String,
    pub model: Model,
}

fn scan_lmstudio(paths: &Paths, scan: &mut Scan) {
    let root = &paths.lmstudio_models;
    let mut repos: BTreeMap<PathBuf, Vec<Found>> = BTreeMap::new();
    for (path, size_bytes) in walk(root, &mut scan.problems) {
        scan.total_bytes += size_bytes;
        let file = Found::new(path, size_bytes);
        let repo = file.folder.iter().take(2).collect();
        repos.entry(repo).or_default().push(file);
    }

    let hub = hub_keys(&paths.lmstudio_hub.join("models"), &mut scan.problems);
    let mut models = Vec::new();
    for (repo, files) in repos {
        let key = hub.get(&repo.to_string_lossy().to_lowercase());
        for mut entry in scan_repo(root, &repo, files, scan) {
            // The key of a model that LM Studio cannot load would only mislead.
            if entry.model.status == Status::Ready {
                entry.model.lms_key = key.cloned().flatten();
            }
            models.push(entry.model);
        }
    }
    remove_ambiguous_keys(&mut models);
    scan.models.extend(models);
}

fn scan_repo(root: &Path, repo: &Path, files: Vec<Found>, scan: &mut Scan) -> Vec<Entry> {
    let (ggufs, others): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|file| stem(&file.name, "gguf").is_some());

    let mut entries = Vec::new();
    let mut helpers = Vec::new();
    for group in GgufGroup::collect(ggufs) {
        let headers = group.read_headers(root);
        match group.helper_kind(&headers) {
            Some(kind) => {
                if let (Some((path, error)), false) = (headers.error, group.is_downloading()) {
                    scan.problems.push(Problem::UnreadableFile { path, error });
                }
                helpers.extend(group.files.into_iter().map(|file| (kind, file)));
            }
            None => entries.push(group.into_entry(root, repo, headers)),
        }
    }

    let mut mlx_folders: BTreeSet<PathBuf> = others
        .iter()
        .filter(|file| stem(&file.name, "safetensors").is_some())
        .map(|file| file.folder.clone())
        .collect();
    if entries.is_empty() && mlx_folders.is_empty() {
        let with_config: BTreeSet<_> = others
            .iter()
            .filter(|file| file.name == "config.json")
            .map(|file| file.folder.clone())
            .collect();
        // Folders inside such a folder belong to the same model.
        mlx_folders = with_config
            .iter()
            .filter(|folder| !folder.ancestors().skip(1).any(|a| with_config.contains(a)))
            .cloned()
            .collect();
    }

    let mut mlx_files: BTreeMap<PathBuf, Vec<Found>> = mlx_folders
        .into_iter()
        .map(|folder| (folder, Vec::new()))
        .collect();
    for file in others {
        let model_folder = file
            .folder
            .ancestors()
            .find(|folder| mlx_files.contains_key(*folder))
            .map(Path::to_owned);
        let known = is_companion(&file.name) || stem(&file.name, "safetensors").is_some();
        match model_folder.and_then(|folder| mlx_files.get_mut(&folder)) {
            Some(files) if known => files.push(file),
            // Goes to the unassigned files below if there is no model.
            None if known => helpers.push((HelperKind::Companion, file)),
            _ => leave_over(scan, root, file),
        }
    }
    for (folder, files) in mlx_files {
        let mut entry = mlx_entry(root, repo, folder, files, MlxConfig::read);
        check_weights(root, &mut entry);
        entries.push(entry);
    }

    entries.sort_by(|a, b| a.model.id.cmp(&b.model.id));
    for (kind, file) in helpers {
        if let Err(file) = attach(root, &mut entries, kind, file) {
            leave_over(scan, root, file);
        }
    }
    for Entry { model, .. } in &mut entries {
        model.size_bytes = model.owned_files().map(|file| file.size_bytes).sum();
    }
    entries
}

fn leave_over(scan: &mut Scan, root: &Path, file: Found) {
    scan.leave_over(root.join(file.path), file.size_bytes);
}

/// Gives a helper file to a model, following the rule at the top of this file.
/// Returns the file if no model can use it.
fn attach(root: &Path, entries: &mut [Entry], kind: HelperKind, file: Found) -> Result<(), Found> {
    let possible: Vec<usize> = (0..entries.len())
        .filter(|&index| {
            kind == HelperKind::Companion || entries[index].model.format == Format::Gguf
        })
        .collect();
    let base_name = helper_base_name(&file.name);
    let same_name: Vec<usize> = possible
        .iter()
        .copied()
        .filter(|&index| entries[index].base_name == base_name)
        .collect();
    let users = if same_name.is_empty() {
        possible
    } else {
        same_name
    };
    let in_same_folder = users
        .iter()
        .copied()
        .find(|&index| entries[index].folder == file.folder);
    let Some(owner) = in_same_folder.or(users.first().copied()) else {
        return Err(file);
    };

    let owner_id = entries[owner].model.id.clone();
    let downloading = file.partial;
    let mut file = file.into_model_file(root);
    for index in users.into_iter().filter(|&index| index != owner) {
        let model = &mut entries[index].model;
        file.also_used_by.push(model.id.clone());
        model.shared.push(SharedFile {
            path: file.path.clone(),
            size_bytes: file.size_bytes,
            owner: owner_id.clone(),
        });
    }
    entries[owner].model.helpers.push(Helper {
        kind,
        downloading,
        file,
    });
    Ok(())
}

const HELPER_NAMES: [(&str, HelperKind); 4] = [
    ("mmproj", HelperKind::Projector),
    ("mtp-", HelperKind::Draft),
    ("dflash", HelperKind::Draft),
    ("dspark", HelperKind::Draft),
];

/// `mmproj-Gemma-BF16.gguf` and `Gemma.mmproj-BF16.gguf` both become `gemma`.
fn helper_base_name(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let stem = split_name(stem).map_or(stem, |(base, ..)| base);
    let base = gguf::split_quantization(stem).0.to_lowercase();
    let mut base = base.as_str();
    for (helper, _) in HELPER_NAMES {
        base = base.strip_prefix(helper).unwrap_or(base);
        base = base.strip_suffix(helper).unwrap_or(base);
    }
    base.trim_matches(['-', '.', '_']).to_owned()
}

/// Known texts, settings and pictures that come with a model. Deliberately a list of what is
/// known: anything else could be weights in another format and must not be deleted unseen.
fn is_companion(name: &str) -> bool {
    const EXTENSIONS: [&str; 15] = [
        "gif", "jinja", "jpeg", "jpg", "json", "lock", "md", "metadata", "pdf", "png", "py", "svg",
        "txt", "yaml", "yml",
    ];
    const NAMES: [&str; 7] = [
        ".DS_Store",
        ".gitattributes",
        ".gitignore",
        "CACHEDIR.TAG",
        "LICENSE",
        "NOTICE",
        "README",
    ];
    NAMES.contains(&name)
        || mlx::is_tokenizer_data(name)
        || EXTENSIONS.iter().any(|end| stem(name, end).is_some())
}

/// One GGUF file, or all parts of a model that is split into several.
pub(crate) struct GgufGroup {
    /// Path of the (first) file, also if it is missing or not finished
    first_path: PathBuf,
    folder: PathBuf,
    /// File name without part number and extension
    pub stem: String,
    part_count: Option<u32>,
    /// In the order of the parts
    pub files: Vec<Found>,
}

/// The combined headers of all parts.
#[derive(Default)]
pub(crate) struct Headers {
    pub info: Option<GgufInfo>,
    error: Option<(PathBuf, String)>,
}

impl Headers {
    /// Must be called in the order of the parts, because only the first one describes the model.
    pub fn add(&mut self, info: GgufInfo) {
        let Some(first) = &mut self.info else {
            self.info = Some(info);
            return;
        };
        first.tensor_count = first.tensor_count.saturating_add(info.tensor_count);
        first.blocks_in_file = first.blocks_in_file.saturating_add(info.blocks_in_file);
        first.per_layer_token_embd_bytes = first
            .per_layer_token_embd_bytes
            .or(info.per_layer_token_embd_bytes);
    }
}

impl GgufGroup {
    pub fn collect(files: Vec<Found>) -> Vec<Self> {
        let mut groups: BTreeMap<PathBuf, Self> = BTreeMap::new();
        for file in files {
            let whole_stem = stem(&file.name, "gguf").unwrap_or(&file.name);
            let (stem, part_count, first_name) = match split_name(whole_stem) {
                Some((base, _, count)) => (
                    base,
                    Some(count),
                    format!("{base}-00001-of-{count:05}.gguf"),
                ),
                None => (whole_stem, None, file.name.clone()),
            };
            let first_path = file.folder.join(first_name);
            groups
                .entry(first_path.clone())
                .or_insert_with(|| Self {
                    first_path,
                    folder: file.folder.clone(),
                    stem: stem.to_owned(),
                    part_count,
                    files: Vec::new(),
                })
                .files
                .push(file);
        }
        let mut groups: Vec<Self> = groups.into_values().collect();
        for group in &mut groups {
            group.files.sort_by(|a, b| a.name.cmp(&b.name));
        }
        groups
    }

    pub fn is_downloading(&self) -> bool {
        self.files.iter().any(|file| file.partial)
    }

    fn read_headers(&self, root: &Path) -> Headers {
        let mut headers = Headers::default();
        for file in self.files.iter().filter(|file| !file.partial) {
            let path = root.join(&file.path);
            match GgufInfo::read(&path) {
                Ok(info) => headers.add(info),
                Err(error) => {
                    headers.error.get_or_insert((path, error.to_string()));
                }
            }
        }
        headers
    }

    pub fn missing_parts(&self, info: Option<&GgufInfo>) -> Option<Missing> {
        let (present, count) = match (self.part_count, info.and_then(|info| info.split.as_ref())) {
            (Some(count), _) => {
                let part = |file: &Found| Some(split_name(stem(&file.name, "gguf")?)?.1);
                let finished = self.files.iter().filter(|file| !file.partial);
                (finished.filter_map(part).collect(), count)
            }
            // The header says that this is only one part, although the file name does not.
            (None, Some(split)) => {
                let count = u32::try_from(split.count).ok()?;
                let index = u32::try_from(split.index.unwrap_or(0)).ok()?;
                (BTreeSet::from([index.checked_add(1)?]), count)
            }
            (None, None) => return None,
        };
        // File names have five digits for the number. More can only be a damaged header.
        let numbers: Vec<u32> = (1..=count.min(99_999))
            .filter(|number| !present.contains(number))
            .collect();
        (!numbers.is_empty()).then_some(Missing::Parts { numbers, of: count })
    }

    /// `None` if this is a model of its own, as far as the headers tell it.
    pub fn helper_kind(&self, headers: &Headers) -> Option<HelperKind> {
        let name = self.stem.to_lowercase();
        let by_name = HELPER_NAMES
            .iter()
            .find(|(start, _)| name.starts_with(start))
            .map(|&(_, kind)| kind);
        if by_name.is_some() {
            return by_name;
        }
        // Its header says it too, but before a download only the name is known.
        if name.starts_with("imatrix") || name.ends_with("imatrix") {
            return Some(HelperKind::Other);
        }

        let info = headers.info.as_ref();
        let kind = info.and_then(|info| info.kind.as_deref());
        // Older files have no type, but all projectors use the architecture "clip".
        let architecture = info.and_then(|info| info.architecture.as_deref());
        if name.contains("mmproj") || kind == Some("mmproj") || architecture == Some("clip") {
            return Some(HelperKind::Projector);
        }
        if kind.is_some_and(|kind| kind != "model") {
            return Some(HelperKind::Other);
        }

        // An mtp file claims to be the whole model, but only has the tensors of one block.
        let info = info?;
        let tensors = match &info.split {
            Some(split) => split.tensor_count?,
            None => info.tensor_count,
        };
        (tensors < info.block_count?).then_some(HelperKind::Draft)
    }

    pub fn into_entry(self, root: &Path, repo: &Path, headers: Headers) -> Entry {
        let Headers { info, error } = headers;
        let status = if self.is_downloading() {
            Status::Downloading
        } else if let Some(parts) = self.missing_parts(info.as_ref()) {
            Status::Incomplete {
                missing: vec![parts],
            }
        } else if let Some((file, error)) = error {
            Status::Unreadable { file, error }
        } else if info.as_ref().is_none_or(|info| info.architecture.is_none()) {
            // llama.cpp cannot load such a file.
            Status::Unreadable {
                file: root.join(&self.first_path),
                error: GgufError::NoArchitecture.to_string(),
            }
        } else {
            Status::Ready
        };

        let (base_name, quantization) = gguf::split_quantization(&self.stem);
        let name = match (base_name, repo.file_name()) {
            // Some repos name their files only after the quantization.
            ("", Some(repo)) => repo.to_string_lossy().into_owned(),
            ("", None) => self.stem.clone(),
            _ => base_name.to_owned(),
        };
        let model = Model {
            id: lmstudio_id(&self.first_path),
            name,
            source: Source::LmStudio,
            format: Format::Gguf,
            files: self
                .files
                .into_iter()
                .map(|file| file.into_model_file(root))
                .collect(),
            helpers: Vec::new(),
            shared: Vec::new(),
            size_bytes: 0,
            quantization: quantization
                .or_else(|| info.as_ref().and_then(|info| info.quantization.clone())),
            architecture: info.as_ref().and_then(|info| info.architecture.clone()),
            max_context: info.as_ref().and_then(|info| info.context_length),
            status,
            lms_key: None,
            gguf: info,
            mlx: None,
        };
        Entry {
            folder: self.folder,
            base_name: base_name.to_lowercase(),
            model,
        }
    }
}

fn lmstudio_id(relative: &Path) -> String {
    format!("lmstudio:{}", relative.display())
}

/// `read_config` is only called if there is a finished config.json.
pub(crate) fn mlx_entry(
    root: &Path,
    repo: &Path,
    folder: PathBuf,
    files: Vec<Found>,
    read_config: impl FnOnce(&Path) -> Result<MlxConfig, JsonError>,
) -> Entry {
    // Files in folders below do not make this folder loadable.
    let finished: Vec<&str> = files
        .iter()
        .filter(|file| !file.partial && file.folder == folder)
        .map(|file| file.name.as_str())
        .collect();

    let missing = mlx_missing(&finished);
    let config_path = root.join(&folder).join("config.json");
    let has_config = finished.contains(&"config.json");
    let config = has_config.then(|| read_config(&config_path));

    let (config, status) = match config {
        _ if files.iter().any(|file| file.partial) => {
            (config.and_then(Result::ok), Status::Downloading)
        }
        _ if !missing.is_empty() => (config.and_then(Result::ok), Status::Incomplete { missing }),
        Some(Err(error)) => {
            let error = error.to_string();
            let file = config_path;
            (None, Status::Unreadable { file, error })
        }
        config => (config.and_then(Result::ok), Status::Ready),
    };

    let last = |path: &Path| match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => String::new(),
    };
    let name = if folder == repo {
        last(repo)
    } else {
        // A folder name such as "4bit" says nothing without the repo.
        format!("{}/{}", last(repo), last(&folder))
    };
    let model = Model {
        id: lmstudio_id(&folder),
        source: Source::LmStudio,
        format: Format::Mlx,
        files: files
            .into_iter()
            .map(|file| file.into_model_file(root))
            .collect(),
        helpers: Vec::new(),
        shared: Vec::new(),
        size_bytes: 0,
        quantization: config
            .as_ref()
            .and_then(|config| config.quantization.clone())
            .or_else(|| mlx::quantization_from_name(&name)),
        architecture: config
            .as_ref()
            .and_then(|config| config.architecture.clone()),
        max_context: config.as_ref().and_then(|config| config.max_context),
        status,
        lms_key: None,
        gguf: None,
        mlx: config.map(|config| config.layout),
        name,
    };
    Entry {
        base_name: model.name.to_lowercase(),
        folder,
        model,
    }
}

/// An interrupted copy has the right names, but not the whole content.
fn check_weights(root: &Path, entry: &mut Entry) {
    if entry.model.status != Status::Ready {
        return;
    }
    let folder = root.join(&entry.folder);
    for file in &entry.model.files {
        let is_weights = file
            .path
            .extension()
            .is_some_and(|end| end == "safetensors");
        if !is_weights || file.path.parent() != Some(&folder) {
            continue;
        }
        let error = match mlx::cut_off(&file.path) {
            Ok(None) => continue,
            Ok(Some(cut_off)) => cut_off.to_string(),
            Err(error) => error.to_string(),
        };
        entry.model.status = Status::Unreadable {
            file: file.path.clone(),
            error,
        };
        return;
    }
}

/// What an MLX model with these file names in its folder still needs.
pub(crate) fn mlx_missing(names: &[&str]) -> Vec<Missing> {
    let mut missing = missing_weights(names);
    if !names.contains(&"config.json") {
        missing.push(Missing::Config);
    }
    if !mlx::has_tokenizer(names.iter().copied()) {
        missing.push(Missing::Tokenizer);
    }
    missing
}

/// Checks the part numbers in the file names. `model.safetensors.index.json` is no help: it can
/// name other parts than the files that LM Studio loads without problems.
fn missing_weights(names: &[&str]) -> Vec<Missing> {
    let weights: Vec<&str> = names
        .iter()
        .filter_map(|name| stem(name, "safetensors"))
        .collect();
    if weights.is_empty() {
        return vec![Missing::Weights];
    }
    let mut sets: BTreeMap<(&str, u32), BTreeSet<u32>> = BTreeMap::new();
    for (base, part, count) in weights.into_iter().filter_map(split_name) {
        sets.entry((base, count)).or_default().insert(part);
    }
    sets.into_iter()
        .filter_map(|((_, of), present)| {
            let numbers: Vec<u32> = (1..=of).filter(|part| !present.contains(part)).collect();
            (!numbers.is_empty()).then_some(Missing::Parts { numbers, of })
        })
        .collect()
}

#[derive(Deserialize)]
struct HubManifest {
    owner: String,
    name: String,
    #[serde(default)]
    dependencies: Vec<HubDependency>,
}

#[derive(Deserialize)]
struct HubDependency {
    purpose: Option<String>,
    #[serde(default)]
    sources: Vec<HubSource>,
}

#[derive(Deserialize)]
struct HubSource {
    user: Option<String>,
    repo: Option<String>,
}

/// Reads which repo folders (`user/repo`, lower case) LM Studio shows under another name.
/// The value is `None` if several names point to the same repo.
fn hub_keys(root: &Path, problems: &mut Vec<Problem>) -> HashMap<String, Option<String>> {
    let mut keys = HashMap::new();
    for path in walk(root, problems).into_keys() {
        // <owner>/<name>/manifest.json
        if path.iter().count() != 3 || !path.ends_with("manifest.json") {
            continue;
        }
        let path = root.join(path);
        let manifest: HubManifest = match read_json(&path) {
            Ok(manifest) => manifest,
            Err(error) => {
                let error = error.to_string();
                problems.push(Problem::UnreadableFile { path, error });
                continue;
            }
        };
        let key = format!("{}/{}", manifest.owner, manifest.name);
        let sources = manifest
            .dependencies
            .into_iter()
            .filter(|dependency| {
                dependency
                    .purpose
                    .as_deref()
                    .is_none_or(|purpose| purpose == "baseModel")
            })
            .flat_map(|dependency| dependency.sources);
        for source in sources {
            let (Some(user), Some(repo)) = (source.user, source.repo) else {
                continue;
            };
            keys.entry(format!("{user}/{repo}").to_lowercase())
                .and_modify(|known: &mut Option<String>| {
                    if known.as_ref() != Some(&key) {
                        *known = None;
                    }
                })
                .or_insert_with(|| Some(key.clone()));
        }
    }
    keys
}

/// LM Studio uses one name for all quantizations of a model. If several are installed, the name
/// alone could load the wrong one.
pub(crate) fn remove_ambiguous_keys(models: &mut [Model]) {
    let mut uses: HashMap<String, usize> = HashMap::new();
    for key in models.iter().filter_map(|model| model.lms_key.clone()) {
        *uses.entry(key).or_default() += 1;
    }
    for model in models {
        if let Some(key) = &model.lms_key
            && uses.get(key).is_some_and(|&count| count > 1)
        {
            model.lms_key = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::gguf::testing::GgufBuilder;
    use crate::mlx::tests::weights;

    const CONFIG: &str = r#"{"model_type": "test", "max_position_embeddings": 4096,
        "quantization": {"bits": 4}}"#;

    struct Disk {
        _root: tempfile::TempDir,
        paths: Paths,
    }

    impl Disk {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let paths = Paths::under(root.path());
            fs::create_dir_all(&paths.lmstudio_models).unwrap();
            Self { _root: root, paths }
        }

        fn write(&self, path: &str, content: impl AsRef<[u8]>) -> &Self {
            let path = self.paths.lmstudio_models.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
            self
        }

        fn model(&self, path: &str) -> &Self {
            self.write(path, GgufBuilder::model("test").build())
        }

        fn mlx(&self, folder: &str) -> &Self {
            self.write(&format!("{folder}/config.json"), CONFIG)
                .write(&format!("{folder}/tokenizer.json"), "{}")
                .write(&format!("{folder}/model.safetensors"), weights(10))
        }

        /// Every test checks that each file is listed exactly once.
        fn scan(&self) -> Scan {
            let scan = scan(&self.paths);
            assert_every_file_once(&scan, &self.paths.lmstudio_models);
            scan
        }

        fn relative(&self, path: &Path) -> String {
            let path = path.strip_prefix(&self.paths.lmstudio_models).unwrap();
            path.to_str().unwrap().to_owned()
        }

        fn helpers(&self, model: &Model) -> Vec<String> {
            let paths = model.helpers.iter().map(|helper| &helper.file.path);
            paths.map(|path| self.relative(path)).collect()
        }

        fn unassigned(&self, scan: &Scan) -> Vec<String> {
            let paths = scan.unassigned.iter().map(|file| &file.path);
            paths.map(|path| self.relative(path)).collect()
        }
    }

    /// Reads the folder a second time, independently of `walk`.
    pub(crate) fn assert_every_file_once(scan: &Scan, root: &Path) {
        fn list(folder: &Path, files: &mut Vec<(PathBuf, u64)>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                if metadata.is_dir() {
                    list(&path, files);
                } else if metadata.is_file() {
                    files.push((path, metadata.len()));
                }
            }
        }
        let mut on_disk = Vec::new();
        list(root, &mut on_disk);
        on_disk.sort();

        let mut listed: Vec<(PathBuf, u64)> = scan
            .models
            .iter()
            .flat_map(Model::owned_files)
            .map(|file| (file.path.clone(), file.size_bytes))
            .collect();
        let unassigned = scan.unassigned.iter();
        listed.extend(unassigned.map(|file| (file.path.clone(), file.size_bytes)));
        listed.sort();
        // The only files that may be missing, and only if they belong to no model
        on_disk.retain(|file| !file.0.ends_with(".DS_Store") || listed.contains(file));
        assert_eq!(listed, on_disk);

        let of_models: u64 = scan.models.iter().map(|model| model.size_bytes).sum();
        let unassigned: u64 = scan.unassigned.iter().map(|file| file.size_bytes).sum();
        assert_eq!(of_models + unassigned, scan.total_bytes);

        let mut ids: Vec<&str> = scan.models.iter().map(|model| model.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), scan.models.len(), "an id appears twice");

        // Shared files are listed the same way from both sides.
        for model in &scan.models {
            for shared in &model.shared {
                let owner = scan.models.iter().find(|m| m.id == shared.owner).unwrap();
                let file = owner.owned_files().find(|file| file.path == shared.path);
                assert!(file.unwrap().also_used_by.contains(&model.id));
            }
            for file in model.owned_files() {
                for user in &file.also_used_by {
                    let user = scan.models.iter().find(|m| m.id == *user).unwrap();
                    assert!(user.shared.iter().any(|shared| shared.path == file.path));
                }
            }
        }
    }

    fn missing_parts(numbers: &[u32], of: u32) -> Status {
        Status::Incomplete {
            missing: vec![Missing::Parts {
                numbers: numbers.to_vec(),
                of,
            }],
        }
    }

    fn incomplete(missing: &[Missing]) -> Status {
        Status::Incomplete {
            missing: missing.to_vec(),
        }
    }

    #[test]
    fn no_folder_and_empty_folder() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        assert_eq!(scan(&paths), Scan::default());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
        assert_eq!(Disk::new().scan(), Scan::default());
    }

    #[test]
    fn single_gguf_file() {
        let disk = Disk::new();
        disk.model("unsloth/Qwen-GGUF/Qwen-UD-IQ4_XS.gguf");
        let scan = disk.scan();
        let [model] = &scan.models[..] else { panic!() };
        assert_eq!(model.id, "lmstudio:unsloth/Qwen-GGUF/Qwen-UD-IQ4_XS.gguf");
        assert_eq!(model.name, "Qwen");
        assert_eq!(model.source, Source::LmStudio);
        assert_eq!(model.format, Format::Gguf);
        assert_eq!(model.quantization.as_deref(), Some("UD-IQ4_XS"));
        assert_eq!(model.architecture.as_deref(), Some("test"));
        assert_eq!(model.max_context, Some(4096));
        assert_eq!(model.status, Status::Ready);
        assert!(model.can_start());
        assert_eq!(model.location(), Some(model.files[0].path.as_path()));
        assert!(scan.problems.is_empty());
    }

    #[test]
    fn an_mlx_model_is_shown_as_a_folder() {
        let disk = Disk::new();
        disk.write("a/M-MLX/assets/a.png", "picture").mlx("a/M-MLX");
        let scan = disk.scan();
        let folder = disk.paths.lmstudio_models.join("a/M-MLX");
        assert_eq!(scan.models[0].location(), Some(folder.as_path()));
    }

    #[test]
    fn two_parts_are_one_model() {
        let disk = Disk::new();
        let first = GgufBuilder::model("test")
            .number("split.count", 2)
            .number("split.tensors.count", 4)
            .build();
        // Like the real second file of Qwen4: no architecture, only one tensor
        let second = GgufBuilder::new()
            .number("split.no", 1)
            .number("split.count", 2)
            .number("split.tensors.count", 4)
            .tensor("per_layer_token_embd.weight", 64)
            .build();
        let size = (first.len() + second.len()) as u64;
        disk.write("a/b/M-Q4_0-00002-of-00002.gguf", second)
            .write("a/b/M-Q4_0-00001-of-00002.gguf", first);
        let scan = disk.scan();
        let [model] = &scan.models[..] else { panic!() };
        assert_eq!(model.status, Status::Ready);
        assert_eq!(model.name, "M");
        assert_eq!(model.quantization.as_deref(), Some("Q4_0"));
        assert_eq!(model.size_bytes, size);
        assert!(model.files[0].path.ends_with("M-Q4_0-00001-of-00002.gguf"));
        let info = model.gguf.as_ref().unwrap();
        assert_eq!(info.tensor_count, 4);
        assert_eq!(info.per_layer_token_embd_bytes, Some(256));
    }

    #[test]
    fn missing_parts_are_named_and_the_id_stays_the_same() {
        let disk = Disk::new();
        disk.model("a/b/M-00003-of-00003.gguf");
        let without_first = disk.scan();
        assert_eq!(without_first.models[0].status, missing_parts(&[1, 2], 3));

        disk.model("a/b/M-00001-of-00003.gguf");
        let scan = disk.scan();
        assert_eq!(scan.models.len(), 1);
        assert_eq!(scan.models[0].status, missing_parts(&[2], 3));
        assert_eq!(scan.models[0].id, without_first.models[0].id);
        assert!(!scan.models[0].can_start());

        // A part under another name: only the header shows that something is missing.
        let disk = Disk::new();
        let part = GgufBuilder::model("test").number("split.count", 2);
        disk.write("a/b/renamed.gguf", part.build());
        assert_eq!(disk.scan().models[0].status, missing_parts(&[2], 2));

        let absurd = part_with_count(u32::MAX);
        disk.write("a/b/renamed.gguf", absurd);
        assert!(matches!(
            disk.scan().models[0].status,
            Status::Incomplete { .. }
        ));
    }

    fn part_with_count(count: u32) -> Vec<u8> {
        GgufBuilder::model("test")
            .number("split.count", count)
            .build()
    }

    #[test]
    fn helper_files_belong_to_the_model_in_the_same_repo() {
        let disk = Disk::new();
        // The type is "model" as in the real file; only the number of tensors gives it away.
        let few_tensors = GgufBuilder::new()
            .string("general.architecture", "test")
            .string("general.type", "model")
            .number("test.block_count", 65)
            .tensor("t", 8)
            .build();
        let projector = |key: &str, value: &str| GgufBuilder::new().string(key, value).build();
        disk.model("a/M-GGUF/M-Q4_K_M.gguf")
            .write("a/M-GGUF/mmproj-M-BF16.gguf", "not even a GGUF file")
            .write("a/M-GGUF/MTP/mtp-M-Q4_0.gguf", &few_tensors)
            .write("a/M-GGUF/x-few-tensors.gguf", &few_tensors)
            .model("a/M-GGUF/dflash-M.gguf")
            .model("a/M-GGUF/DSpark-M.gguf")
            .write("a/M-GGUF/vision.gguf", projector("general.type", "mmproj"))
            .write(
                "a/M-GGUF/old.gguf",
                projector("general.architecture", "clip"),
            )
            .write(
                "a/M-GGUF/imatrix.gguf",
                projector("general.type", "imatrix"),
            )
            .model("a/M-GGUF/M.imatrix.gguf")
            .write("a/M-GGUF/README.md", "text")
            .model("a/Other-GGUF/Other-Q4_K_M.gguf");
        let scan = disk.scan();
        let [model, other] = &scan.models[..] else {
            panic!()
        };
        assert_eq!(model.status, Status::Ready);
        assert_eq!(model.files.len(), 1);
        assert!(other.helpers.is_empty());

        let mut kinds: Vec<_> = model
            .helpers
            .iter()
            .map(|helper| (disk.relative(&helper.file.path), helper.kind))
            .collect();
        kinds.sort_by(|a, b| a.0.cmp(&b.0));
        let kinds: Vec<_> = kinds.iter().map(|(p, kind)| (&p[9..], *kind)).collect();
        assert_eq!(
            kinds,
            [
                ("DSpark-M.gguf", HelperKind::Draft),
                ("M.imatrix.gguf", HelperKind::Other),
                ("MTP/mtp-M-Q4_0.gguf", HelperKind::Draft),
                ("README.md", HelperKind::Companion),
                ("dflash-M.gguf", HelperKind::Draft),
                ("imatrix.gguf", HelperKind::Other),
                ("mmproj-M-BF16.gguf", HelperKind::Projector),
                ("old.gguf", HelperKind::Projector),
                ("vision.gguf", HelperKind::Projector),
                ("x-few-tensors.gguf", HelperKind::Draft),
            ]
        );
        // The damaged projector does not make the model unusable, but is reported.
        assert!(
            matches!(&scan.problems[..], [Problem::UnreadableFile { path, .. }]
            if path.ends_with("mmproj-M-BF16.gguf"))
        );
    }

    #[test]
    fn several_quantizations_share_a_helper() {
        let disk = Disk::new();
        disk.model("a/M-GGUF/M-Q8_0.gguf")
            .model("a/M-GGUF/M-Q4_K_M.gguf")
            .model("a/M-GGUF/mmproj-M-f16.gguf");
        let scan = disk.scan();
        let [q4, q8] = &scan.models[..] else { panic!() };
        assert_eq!(disk.helpers(q4), ["a/M-GGUF/mmproj-M-f16.gguf"]);
        assert_eq!(q4.helpers[0].file.also_used_by, [q8.id.as_str()]);
        assert!(q8.helpers.is_empty());
        assert_eq!(q8.shared[0].owner, q4.id);
        assert_eq!(q8.total_bytes(), q8.size_bytes + q8.shared[0].size_bytes);

        // Without the first model, the helper belongs to the second one.
        fs::remove_file(&q4.files[0].path).unwrap();
        let scan = disk.scan();
        assert_eq!(
            disk.helpers(&scan.models[0]),
            ["a/M-GGUF/mmproj-M-f16.gguf"]
        );
        assert!(scan.models[0].helpers[0].file.also_used_by.is_empty());
    }

    #[test]
    fn different_models_in_one_repo_get_the_helper_with_their_name() {
        let disk = Disk::new();
        disk.model("a/Mix/Big-27B-Q4_K_M.gguf")
            .model("a/Mix/Small-4B-Q4_K_M.gguf")
            .model("a/Mix/mmproj-Small-4B-BF16.gguf")
            .model("a/Mix/Big-27B.mmproj-f16.gguf")
            .model("a/Mix/extra/mmproj-F16.gguf");
        let scan = disk.scan();
        let [big, small] = &scan.models[..] else {
            panic!()
        };
        let general = "a/Mix/extra/mmproj-F16.gguf";
        assert_eq!(
            disk.helpers(big),
            ["a/Mix/Big-27B.mmproj-f16.gguf", general]
        );
        assert!(big.helpers[0].file.also_used_by.is_empty());
        // A name without a model could be for either of them.
        assert_eq!(big.helpers[1].file.also_used_by, [small.id.as_str()]);
        assert_eq!(disk.helpers(small), ["a/Mix/mmproj-Small-4B-BF16.gguf"]);
        assert!(small.helpers[0].file.also_used_by.is_empty());
    }

    #[test]
    fn a_helper_belongs_to_the_model_in_its_folder() {
        let disk = Disk::new();
        for folder in ["a/M/Q4_0", "a/M/Q8_0"] {
            disk.model(&format!("{folder}/M-{}.gguf", &folder[4..]))
                .model(&format!("{folder}/mmproj-F16.gguf"));
        }
        let scan = disk.scan();
        assert_eq!(disk.helpers(&scan.models[0]), ["a/M/Q4_0/mmproj-F16.gguf"]);
        assert_eq!(disk.helpers(&scan.models[1]), ["a/M/Q8_0/mmproj-F16.gguf"]);
    }

    #[test]
    fn files_without_a_model_are_unassigned() {
        let disk = Disk::new();
        disk.model("a/Only-Helper/mmproj-F16.gguf")
            .write("a/Only-Helper/README.md", "text")
            .write(".DS_Store", "x")
            .model("a/M/M-Q4_0.gguf")
            .write("a/M/pytorch_model.bin", "other weights")
            .mlx("a/Mlx")
            .write("a/Mlx/onnx/model.onnx", "other weights")
            .model("a/Mlx/mmproj-F16.gguf");
        let scan = disk.scan();
        assert_eq!(scan.models.len(), 2);
        assert_eq!(
            disk.unassigned(&scan),
            [
                "a/M/pytorch_model.bin",
                "a/Mlx/mmproj-F16.gguf",
                "a/Mlx/onnx/model.onnx",
                "a/Only-Helper/README.md",
                "a/Only-Helper/mmproj-F16.gguf",
            ]
        );
    }

    #[test]
    fn complete_mlx_model() {
        let disk = Disk::new();
        disk.write("a/M-MLX/config.json", CONFIG)
            .write("a/M-MLX/tokenizer.json", "{}")
            .write("a/M-MLX/model-00001-of-00002.safetensors", weights(10))
            .write("a/M-MLX/model-00002-of-00002.safetensors", weights(20))
            // Names more parts than there are, like the real Qwen3-VL-8B
            .write(
                "a/M-MLX/model.safetensors.index.json",
                r#"{"weight_map":
                {"x": "model-00004-of-00004.safetensors"}}"#,
            )
            .write("a/M-MLX/assets/picture.png", "png");
        let scan = disk.scan();
        let [model] = &scan.models[..] else { panic!() };
        assert_eq!(model.id, "lmstudio:a/M-MLX");
        assert_eq!(model.name, "M-MLX");
        assert_eq!(model.format, Format::Mlx);
        assert_eq!(model.status, Status::Ready);
        assert_eq!(model.files.len(), 6);
        assert_eq!(model.quantization.as_deref(), Some("4bit"));
        assert_eq!(model.architecture.as_deref(), Some("test"));
        assert_eq!(model.max_context, Some(4096));
    }

    #[test]
    fn mlx_weights_that_are_cut_off() {
        let disk = Disk::new();
        let whole = weights(1000);
        disk.mlx("a/Copy")
            .write("a/Copy/model-00001-of-00002.safetensors", &whole)
            .write("a/Copy/model-00002-of-00002.safetensors", &whole[..900]);
        // Weights in a folder below belong to something else that LM Studio does not load.
        disk.mlx("a/Whole")
            .write("a/Whole/adapter/model.safetensors", &whole[..900]);
        let scan = disk.scan();
        let copy = scan.models.iter().find(|model| model.name == "Copy");
        let Status::Unreadable { file, error } = &copy.unwrap().status else {
            panic!("{scan:?}")
        };
        assert!(file.ends_with("a/Copy/model-00002-of-00002.safetensors"));
        let expected = format!(
            "the file is cut off: {} bytes expected, 900 found",
            whole.len()
        );
        assert_eq!(error, &expected);
        let whole = scan.models.iter().find(|model| model.name == "Whole");
        assert_eq!(whole.unwrap().status, Status::Ready);
    }

    #[test]
    fn incomplete_mlx_models() {
        let disk = Disk::new();
        disk.write("a/Weights-8bit/model.safetensors", "1")
            .write("a/Config/config.json", CONFIG)
            .write("a/Config/chat_template.jinja", "x")
            .write("a/Config/1_Pooling/config.json", "{}")
            .mlx("a/Part")
            .write("a/Part/model-00001-of-00003.safetensors", "1")
            .mlx("a/Broken")
            .write("a/Broken/config.json", "{");
        let scan = disk.scan();
        let [broken, config, part, weights] = &scan.models[..] else {
            panic!()
        };
        assert!(matches!(&broken.status, Status::Unreadable { file, .. }
            if file.ends_with("a/Broken/config.json")));
        assert_eq!(
            config.status,
            incomplete(&[Missing::Weights, Missing::Tokenizer])
        );
        assert_eq!(config.files.len(), 3);
        assert_eq!(part.status, missing_parts(&[2, 3], 3));
        assert_eq!(
            weights.status,
            incomplete(&[Missing::Config, Missing::Tokenizer])
        );
        assert_eq!(weights.quantization.as_deref(), Some("8bit"));
    }

    #[test]
    fn several_mlx_models_in_one_repo() {
        let disk = Disk::new();
        disk.mlx("a/M/4bit")
            .mlx("a/M/8bit")
            .write("a/M/README.md", "text");
        let scan = disk.scan();
        let [four, eight] = &scan.models[..] else {
            panic!()
        };
        assert_eq!(
            (four.name.as_str(), eight.name.as_str()),
            ("M/4bit", "M/8bit")
        );
        assert_eq!(disk.helpers(four), ["a/M/README.md"]);
        assert_eq!(four.helpers[0].file.also_used_by, [eight.id.as_str()]);
    }

    #[test]
    fn gguf_and_mlx_in_one_folder() {
        let disk = Disk::new();
        disk.mlx("a/M").model("a/M/M-Q4_0.gguf");
        let scan = disk.scan();
        let [mlx, gguf] = &scan.models[..] else {
            panic!()
        };
        assert_eq!((mlx.format, mlx.files.len()), (Format::Mlx, 3));
        assert_eq!((gguf.format, gguf.files.len()), (Format::Gguf, 1));

        // A config.json next to GGUF files is no MLX model.
        let disk = Disk::new();
        disk.model("a/M/M-Q4_0.gguf")
            .write("a/M/config.json", CONFIG);
        assert_eq!(disk.scan().models.len(), 1);
    }

    #[test]
    fn unfinished_downloads() {
        for files in [
            &["M-Q4_0.gguf.part"][..],
            &["downloading_M-Q4_0.gguf"],
            &["downloading_M-Q4_0.gguf.part"],
            &["M-Q4_0.gguf", "M-Q4_0.gguf.aria2"],
        ] {
            let disk = Disk::new();
            for file in files {
                disk.write(&format!("a/M/{file}"), "partly");
            }
            let scan = disk.scan();
            let [model] = &scan.models[..] else { panic!() };
            assert_eq!(model.id, "lmstudio:a/M/M-Q4_0.gguf");
            assert_eq!(model.status, Status::Downloading);
            assert_eq!(model.files.len(), files.len());
            assert!(scan.problems.is_empty());
        }

        let disk = Disk::new();
        disk.model("a/Split/M-00001-of-00002.gguf")
            .write("a/Split/M-00002-of-00002.gguf.part", "partly")
            .write("a/Mlx/config.json", CONFIG)
            .write("a/Mlx/downloading_model.safetensors.part", "partly")
            .model("a/Helper/M-Q4_0.gguf")
            .write("a/Helper/mmproj-F16.gguf.part", "partly");
        let scan = disk.scan();
        let [helper, mlx, split] = &scan.models[..] else {
            panic!()
        };
        assert_eq!(split.status, Status::Downloading);
        assert_eq!(split.architecture.as_deref(), Some("test"));
        assert_eq!(mlx.status, Status::Downloading);
        // The model itself is there.
        assert_eq!(helper.status, Status::Ready);
        assert!(helper.helpers[0].downloading);
    }

    #[test]
    fn damaged_files_are_entries_and_do_not_stop_the_scan() {
        let disk = Disk::new();
        let mut cut_off = GgufBuilder::model("test").build();
        cut_off.pop();
        disk.write("a/M/Empty-Q4_0.gguf", "")
            .write("a/M/Cut-Q4_0.gguf", cut_off)
            .write("a/M/Web-Q4_0.gguf", "<html>404</html>")
            .write("a/M/Vague-Q4_0.gguf", GgufBuilder::new().build())
            .model("a/M/Zoo-Q4_0.gguf");
        let scan = disk.scan();
        let states: Vec<_> = scan
            .models
            .iter()
            .map(|m| (m.name.as_str(), m.can_start()))
            .collect();
        assert_eq!(
            states,
            [
                ("Cut", false),
                ("Empty", false),
                ("Vague", false),
                ("Web", false),
                ("Zoo", true)
            ]
        );
        assert!(
            matches!(&scan.models[0].status, Status::Unreadable { error, .. }
            if error.contains("cut off"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_ignored_and_reported() {
        use std::os::unix::fs::symlink;
        let disk = Disk::new();
        disk.model("a/M/M-Q4_0.gguf");
        let models = &disk.paths.lmstudio_models;
        symlink(
            models.join("a/M/M-Q4_0.gguf"),
            models.join("a/M/Link-Q4_0.gguf"),
        )
        .unwrap();
        symlink(models.join("a"), models.join("b")).unwrap();
        symlink(models, models.join("a/loop")).unwrap();
        let scan = disk.scan();
        assert_eq!(scan.models.len(), 1);
        assert_eq!(scan.problems.len(), 3);
        assert!(
            scan.problems
                .iter()
                .all(|p| matches!(p, Problem::Ignored { .. }))
        );
    }

    #[cfg(unix)]
    #[test]
    fn files_and_folders_without_permission() {
        use std::os::unix::fs::PermissionsExt;
        let disk = Disk::new();
        disk.model("a/M/M-Q4_0.gguf").model("a/Closed/X-Q4_0.gguf");
        let models = &disk.paths.lmstudio_models;
        let set_mode = |path: &str, mode| {
            fs::set_permissions(models.join(path), fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode("a/M/M-Q4_0.gguf", 0);
        set_mode("a/Closed", 0);
        let scan = scan(&disk.paths);
        // Lets the temporary folder be removed again.
        set_mode("a/Closed", 0o755);
        assert_eq!(scan.models.len(), 1);
        assert!(matches!(scan.models[0].status, Status::Unreadable { .. }));
        assert!(
            matches!(&scan.problems[..], [Problem::UnreadableFolder { path, .. }]
            if path.ends_with("a/Closed"))
        );
    }

    #[test]
    fn lms_keys_from_the_hub() {
        let disk = Disk::new();
        let hub = |path: &str, content: &str| {
            let path = disk.paths.lmstudio_hub.join("models").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        hub(
            "google/gemma/manifest.json",
            r#"{"type": "model", "owner": "google", "name": "gemma", "revision": 4,
                "dependencies": [{"type": "model", "purpose": "baseModel", "sources": [
                    {"type": "huggingface", "user": "Community", "repo": "Gemma-MLX-4bit"},
                    {"type": "other"}]}]}"#,
        );
        hub(
            "qwen/two/manifest.json",
            r#"{"owner": "qwen", "name": "two", "dependencies": [{"sources": [
                {"user": "a", "repo": "Two-GGUF"}, {"user": "a", "repo": "Broken"}]}]}"#,
        );
        hub("x/broken/manifest.json", "{");
        disk.mlx("community/gemma-mlx-4bit")
            .model("a/Two-GGUF/Two-Q4_0.gguf")
            .model("a/None/None-Q4_0.gguf")
            .write("a/Broken/config.json", CONFIG);
        let keys = |scan: &Scan| -> Vec<(String, Option<String>)> {
            let models = scan.models.iter();
            models
                .map(|m| (m.name.clone(), m.lms_key.clone()))
                .collect()
        };
        let scan = disk.scan();
        assert_eq!(
            keys(&scan),
            [
                ("Broken".into(), None),
                ("None".into(), None),
                ("Two".into(), Some("qwen/two".into())),
                ("gemma-mlx-4bit".into(), Some("google/gemma".into())),
            ]
        );
        assert_eq!(scan.problems.len(), 1);

        // With a second quantization the key could mean either of them.
        disk.model("a/Two-GGUF/Two-Q8_0.gguf");
        let keys = keys(&disk.scan());
        assert_eq!(keys[2..4], [("Two".into(), None), ("Two".into(), None)]);
    }

    #[test]
    fn part_numbers_in_file_names() {
        assert_eq!(split_name("M-00001-of-00002"), Some(("M", 1, 2)));
        for name in [
            "M",
            "M-1-of-2",
            "M-00000-of-00002",
            "M-00003-of-00002",
            "M-000001-of-000002",
            "00001-of-00002",
            "M-+0001-of-00002",
        ] {
            assert_eq!(split_name(name), None, "{name}");
        }
    }
}
