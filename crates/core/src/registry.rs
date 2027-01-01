//! The app's own list of models that can be started, stored as `models.toml`.
//!
//! The terminal commands get a copy of it, see [`crate::export_zsh`]. All rules for values are
//! checked before saving and after loading, so the rest of the app can rely on them.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike};

use crate::atomic_file::{self, Pending};
use crate::lm_studio::OWN_PREFIX;
use crate::model::Model;
use crate::paths::Paths;

const VERSION: u32 = 1;
/// The list as it was before the first entry for Splash. LlmManager 1.0.0 cannot read such an entry,
/// so this is the way back to it.
const BEFORE_SPLASH: &str = "before-splash";
/// llama-server keeps old prompts in memory, by default up to 8 GB. That is too much for a Mac on
/// which the model itself hardly fits.
const NEW_FLAGS: [&str; 2] = ["--cache-ram", "1024"];
/// How often a change starts again because somebody else has changed the file at the same moment
const MAX_TRIES: usize = 5;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    /// Key of the model that starts if no other one is chosen
    pub default_key: Option<String>,
    /// In the order of the menu
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Short name for the terminal: `llm-start <key>`
    pub key: String,
    pub runner: Runner,
    /// Name of the model for programs that use the server, see [`Entry::model_name`]
    pub alias: String,
    pub context: u64,
    pub extra_flags: Vec<String>,
    pub description: String,
    /// Free text with any number of lines
    pub notes: String,
}

/// The program that runs the model, and how it finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runner {
    LlamaCpp {
        file: PathBuf,
    },
    /// `lms_key` is the name for `lms load`.
    LmStudio {
        lms_key: String,
    },
    /// A GGUF file like for llama.cpp, but for the server of Inco AI, see [`crate::splash`]
    Splash {
        file: PathBuf,
    },
}

impl Runner {
    /// The name of the program for the user
    pub fn program(&self) -> &'static str {
        match self {
            Self::LlamaCpp { .. } => "llama.cpp",
            Self::LmStudio { .. } => "LM Studio",
            Self::Splash { .. } => "Splash",
        }
    }

    /// Whether `llm-start` can start it. Only such an entry is in the list of the terminal commands,
    /// so an edit of that list says nothing about the others.
    pub fn is_for_llm_start(&self) -> bool {
        match self {
            Self::LlamaCpp { .. } => true,
            Self::LmStudio { .. } | Self::Splash { .. } => false,
        }
    }

    /// The model file, if the program gets one from the app
    pub fn file(&self) -> Option<&Path> {
        match self {
            Self::LlamaCpp { file } | Self::Splash { file } => Some(file),
            Self::LmStudio { .. } => None,
        }
    }
}

impl Entry {
    /// Whether the file to start is gone. Such an entry stays in the list, because the file may
    /// only be on its way or on another disk. LM Studio knows its files itself.
    pub fn is_file_missing(&self) -> bool {
        self.runner.file().is_some_and(|file| !file.is_file())
    }

    /// For a model of LM Studio that has no entry yet. `taken` are the keys that already exist.
    pub fn for_lm_studio(lms_key: &str, context: u64, taken: &[&str]) -> Self {
        // `qwen/qwen3-vl-8b` becomes `qwen3-vl-8b`.
        let name = lms_key.rsplit('/').next().unwrap_or(lms_key);
        let runner = Runner::LmStudio {
            lms_key: lms_key.to_owned(),
        };
        Self::new(runner, name, "mlx", context, taken)
    }

    /// The same for a GGUF file. The flags are a suggestion that the user can change.
    pub fn for_llama_cpp(file: &Path, name: &str, context: u64, taken: &[&str]) -> Self {
        let runner = Runner::LlamaCpp {
            file: file.to_owned(),
        };
        Self {
            extra_flags: NEW_FLAGS.map(str::to_owned).into(),
            ..Self::new(runner, name, "gguf", context, taken)
        }
    }

    /// The same file, but in Splash. `name` belongs to the entry of llama.cpp, if there is one.
    pub fn for_splash(file: &Path, name: &str, context: u64, taken: &[&str]) -> Self {
        let runner = Runner::Splash {
            file: file.to_owned(),
        };
        Self::new(runner, &format!("{name}-splash"), "splash", context, taken)
    }

    /// `otherwise` is the key if the name has no character that a key may have.
    fn new(runner: Runner, name: &str, otherwise: &str, context: u64, taken: &[&str]) -> Self {
        let name: String = name
            .to_lowercase()
            .chars()
            .map(|c| match c {
                'a'..='z' | '0'..='9' | '.' | '_' | '-' => c,
                _ => '-',
            })
            .collect();
        let name = name.trim_start_matches(['.', '_', '-']);
        let key = free_key(if name.is_empty() { otherwise } else { name }, taken);
        Self {
            alias: key.clone(),
            key,
            runner,
            context,
            extra_flags: Vec::new(),
            description: String::new(),
            notes: String::new(),
        }
    }

    /// What other programs have to send as the name of the model. In LM Studio, the name also
    /// tells which models the app has loaded.
    pub fn model_name(&self) -> String {
        match &self.runner {
            Runner::LlamaCpp { .. } | Runner::Splash { .. } => self.alias.clone(),
            Runner::LmStudio { .. } => format!("{OWN_PREFIX}{}", self.alias),
        }
    }

    pub fn starts(&self, model: &Model) -> bool {
        match &self.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => {
                model.files.first().is_some_and(|f| f.path == *file)
            }
            Runner::LmStudio { lms_key } => model.lms_key.as_ref() == Some(lms_key),
        }
    }
}

/// `name`, or with a number if there is already an entry with this key.
pub(crate) fn free_key(name: &str, taken: &[&str]) -> String {
    let mut key = name.to_owned();
    let mut number = 2;
    while taken.contains(&key.as_str()) {
        key = format!("{name}-{number}");
        number += 1;
    }
    key
}

/// A value that must not be in the list.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvalidEntry {
    #[error("the key \"{0}\" appears twice")]
    DuplicateKey(String),
    #[error(
        "the key \"{0}\" is not allowed: only a-z, 0-9, dot, underscore and hyphen, \
         starting with a letter or digit"
    )]
    Key(String),
    #[error("the default model \"{0}\" is not in the list")]
    UnknownDefault(String),
    #[error("{key}: the context must be greater than 0")]
    Context { key: String },
    /// llama-serve splits the flags at spaces, so one flag would become several.
    #[error("{key}: the extra flag \"{flag}\" is empty or contains a space")]
    Flag { key: String, flag: String },
    #[error("{key}: the text contains a character that cannot be stored")]
    Text { key: String },
}

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot write {}: {source}", path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("{} is damaged: {message}", path.display())]
    Damaged { path: PathBuf, message: String },
    #[error(
        "{} was written by a newer version of LlmManager (format {found}, known is {VERSION})",
        path.display()
    )]
    NewerVersion { path: PathBuf, found: i64 },
    #[error(transparent)]
    Invalid(#[from] InvalidEntry),
    #[error("cannot convert the model list to TOML: {0}")]
    Convert(#[from] toml::ser::Error),
}

/// The file as it is stored. An unknown field is an error, because saving would drop it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListFile {
    version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    #[serde(default)]
    models: Vec<EntryFile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryFile {
    key: String,
    runner: RunnerName,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lms_key: Option<String>,
    alias: String,
    context: u64,
    #[serde(default)]
    extra_flags: Vec<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    notes: String,
}

/// One entry in the way in which it is written into the file
#[derive(Serialize)]
struct NewEntryFile {
    models: [EntryFile; 1],
}

/// All fields of [`EntryFile`]
const FIELDS: [&str; 9] = [
    "key",
    "runner",
    "file",
    "lms_key",
    "alias",
    "context",
    "extra_flags",
    "description",
    "notes",
];

/// The list after a change, and what the entries were called before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Changed {
    pub registry: Registry,
    /// Former and new keys, so a renamed entry is not mistaken for another one
    pub renamed: Vec<(String, String)>,
    /// If the file still has the second text, it gets the first one again.
    pub former_text: Option<FormerText>,
}

impl From<Registry> for Changed {
    fn from(registry: Registry) -> Self {
        Self {
            registry,
            renamed: Vec::new(),
            former_text: None,
        }
    }
}

/// The whole file before and after a change that may be taken back. An entry does not know the
/// comments that the user has written next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormerText {
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

/// An entry that comes back, and where it was
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub entry: Entry,
    pub index: usize,
    /// Key of the entry in front of it. Tells more than the number if the list has changed since.
    pub behind: Option<String>,
}

impl Changed {
    /// Whether the former text says the same as the new list
    fn fits(&self, path: &Path, text: &FormerText) -> bool {
        Registry::from_bytes(path, &text.before).is_ok_and(|former| former == self.registry)
    }
}

/// One change that the user makes. It names what the user has seen, so it is never applied to an
/// entry that somebody else has changed in the meantime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    /// Adds an entry at the end.
    Add {
        entry: Entry,
        is_default: bool,
    },
    /// Adds an entry for a file that was just downloaded, at the end and never as the default. If its
    /// key is taken by now, it gets a number. Changes nothing if there is an entry for the file, so
    /// it does not matter if this happens twice.
    AddDownloaded(Entry),
    Change {
        before: Entry,
        after: Entry,
        is_default: bool,
    },
    /// Only from the list. The model files stay.
    Remove(Entry),
    /// All entries of a model whose files are gone. Never the default.
    RemoveAll(Vec<Entry>),
    /// Takes that back. The places are in the order of the list.
    Restore {
        places: Vec<Place>,
        text: FormerText,
    },
    MoveUp(String),
    MoveDown(String),
    MakeDefault(String),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error("the entry was changed in the meantime")]
    ChangedMeanwhile,
    #[error("there is already an entry with the key \"{0}\"")]
    KeyTaken(String),
    #[error("\"{0}\" is the default model")]
    IsDefault(String),
}

impl Edit {
    pub(crate) fn apply(&self, current: &Registry) -> Result<Changed, EditError> {
        let mut changed = Changed::from(current.clone());
        let registry = &mut changed.registry;
        let position = |key: &str| {
            let found = current.entries.iter().position(|entry| entry.key == key);
            found.ok_or(EditError::ChangedMeanwhile)
        };
        let unchanged = |before: &Entry| {
            let index = position(&before.key)?;
            let is_same = current.entries[index] == *before;
            is_same.then_some(index).ok_or(EditError::ChangedMeanwhile)
        };
        let check_key = |key: &str| match current.get(key) {
            Some(_) => Err(EditError::KeyTaken(key.to_owned())),
            None => Ok(()),
        };
        match self {
            Self::Add { entry, is_default } => {
                check_key(&entry.key)?;
                if *is_default || registry.entries.is_empty() {
                    registry.default_key = Some(entry.key.clone());
                }
                registry.entries.push(entry.clone());
            }
            Self::AddDownloaded(entry) => {
                let is_there = |known: &Entry| known.runner == entry.runner;
                if !current.entries.iter().any(is_there) {
                    let keys = current.entries.iter().map(|entry| entry.key.as_str());
                    let key = free_key(&entry.key, &keys.collect::<Vec<_>>());
                    registry.entries.push(Entry {
                        alias: key.clone(),
                        key,
                        ..entry.clone()
                    });
                }
            }
            Self::Change {
                before,
                after,
                is_default,
            } => {
                let index = unchanged(before)?;
                if after.key != before.key {
                    check_key(&after.key)?;
                    let renamed = (before.key.clone(), after.key.clone());
                    changed.renamed.push(renamed);
                }
                if *is_default || registry.default_key.as_ref() == Some(&before.key) {
                    registry.default_key = Some(after.key.clone());
                }
                registry.entries[index] = after.clone();
            }
            Self::Remove(before) => {
                let index = unchanged(before)?;
                if registry.default_key.as_ref() == Some(&before.key) {
                    if registry.entries.len() > 1 {
                        return Err(EditError::IsDefault(before.key.clone()));
                    }
                    registry.default_key = None;
                }
                registry.entries.remove(index);
            }
            Self::RemoveAll(entries) => {
                for entry in entries {
                    unchanged(entry)?;
                    if registry.default_key.as_ref() == Some(&entry.key) {
                        return Err(EditError::IsDefault(entry.key.clone()));
                    }
                }
                registry.entries.retain(|entry| !entries.contains(entry));
            }
            Self::Restore { places, text } => {
                for place in places {
                    check_key(&place.entry.key)?;
                    let list = &mut registry.entries;
                    let is_former = |entry: &Entry| Some(&entry.key) == place.behind.as_ref();
                    let index = match (list.iter().position(is_former), &place.behind) {
                        (Some(index), _) => index + 1,
                        (None, None) => 0,
                        (None, Some(_)) => place.index.min(list.len()),
                    };
                    list.insert(index, place.entry.clone());
                }
                changed.former_text = Some(text.clone());
            }
            Self::MoveUp(key) => {
                let index = position(key)?;
                registry.entries.swap(index, index.saturating_sub(1));
            }
            Self::MoveDown(key) => {
                let index = position(key)?;
                let last = registry.entries.len() - 1;
                registry.entries.swap(index, (index + 1).min(last));
            }
            Self::MakeDefault(key) => {
                position(key)?;
                registry.default_key = Some(key.clone());
            }
        }
        Ok(changed)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RunnerName {
    LlamaCpp,
    LmStudio,
    Splash,
}

impl From<&Entry> for EntryFile {
    fn from(entry: &Entry) -> Self {
        let (runner, file, lms_key) = match &entry.runner {
            Runner::LlamaCpp { file } => (RunnerName::LlamaCpp, Some(file.clone()), None),
            Runner::LmStudio { lms_key } => (RunnerName::LmStudio, None, Some(lms_key.clone())),
            Runner::Splash { file } => (RunnerName::Splash, Some(file.clone()), None),
        };
        Self {
            key: entry.key.clone(),
            runner,
            file,
            lms_key,
            alias: entry.alias.clone(),
            context: entry.context,
            extra_flags: entry.extra_flags.clone(),
            description: entry.description.clone(),
            notes: entry.notes.clone(),
        }
    }
}

impl TryFrom<EntryFile> for Entry {
    type Error = String;

    fn try_from(entry: EntryFile) -> Result<Self, String> {
        let runner = match (entry.runner, entry.file, entry.lms_key) {
            (RunnerName::LlamaCpp, Some(file), None) => Runner::LlamaCpp { file },
            (RunnerName::LmStudio, None, Some(lms_key)) => Runner::LmStudio { lms_key },
            (RunnerName::Splash, Some(file), None) => Runner::Splash { file },
            (RunnerName::LlamaCpp, ..) => {
                return Err(format!(
                    "{}: llama_cpp needs file and no lms_key",
                    entry.key
                ));
            }
            (RunnerName::LmStudio, ..) => {
                return Err(format!(
                    "{}: lm_studio needs lms_key and no file",
                    entry.key
                ));
            }
            (RunnerName::Splash, ..) => {
                return Err(format!("{}: splash needs file and no lms_key", entry.key));
            }
        };
        Ok(Self {
            key: entry.key,
            runner,
            alias: entry.alias,
            context: entry.context,
            extra_flags: entry.extra_flags,
            description: entry.description,
            notes: entry.notes,
        })
    }
}

impl Registry {
    /// `None` if there is no list yet.
    ///
    /// Unlike damaged settings, a damaged list is never renamed or replaced: it holds work of the
    /// user, and without it the next start would import the old zsh list again.
    pub fn load(paths: &Paths) -> Result<Option<Self>, RegistryError> {
        let path = paths.models_file();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(RegistryError::Read { path, source }),
        };
        let registry = Self::from_bytes(&path, &bytes)?;
        registry.validate()?;
        Ok(Some(registry))
    }

    fn from_bytes(path: &Path, bytes: &[u8]) -> Result<Self, RegistryError> {
        let damaged = |message: String| RegistryError::Damaged {
            path: path.to_owned(),
            message,
        };
        let text = str::from_utf8(bytes).map_err(|error| damaged(error.to_string()))?;
        let table: toml::Table = text
            .parse()
            .map_err(|e: toml::de::Error| damaged(e.to_string()))?;
        // Before anything else: other fields may have another meaning in a newer version.
        match table.get("version").and_then(toml::Value::as_integer) {
            Some(found) if found > i64::from(VERSION) => {
                return Err(RegistryError::NewerVersion {
                    path: path.to_owned(),
                    found,
                });
            }
            Some(found) if found == i64::from(VERSION) => {}
            _ => return Err(damaged("the version is missing or wrong".to_owned())),
        }
        let file: ListFile = toml::from_str(text).map_err(|error| damaged(error.to_string()))?;
        let entries = file.models.into_iter().map(Entry::try_from);
        Ok(Self {
            default_key: file.default,
            entries: entries.collect::<Result<_, _>>().map_err(damaged)?,
        })
    }

    /// Writes a new file. To change an existing one, use [`Self::update`].
    pub fn save(&self, paths: &Paths) -> Result<(), RegistryError> {
        self.validate()?;
        let text = self.to_text()?;
        let path = paths.models_file();
        atomic_file::write(&path, text.as_bytes())
            .map_err(|source| RegistryError::Write { path, source })
    }

    /// Saves the context of `entry`, or the whole entry if the list does not have it yet.
    pub fn remember(paths: &Paths, entry: &Entry) -> Result<(), RegistryError> {
        let remembered = Self::update(paths, |current| {
            let mut registry = current.clone();
            // The key may have been changed since the start, the model is still the same.
            let same = |other: &Entry| other.runner == entry.runner;
            let known = registry.entries.iter();
            let known = known
                .clone()
                .position(|other| same(other) && other.key == entry.key)
                .or_else(|| known.clone().position(same));
            match known {
                Some(index) => registry.entries[index].context = entry.context,
                None => registry.entries.push(entry.clone()),
            }
            Ok::<_, RegistryError>(registry.into())
        });
        remembered.map(|_| ())
    }

    /// Changes the list in the file and returns the new one. `change` gets the list as it is in the
    /// file at this moment, not as the app has read it some time ago.
    ///
    /// Everything that does not change stays as it is in the file, also comments. If somebody else
    /// saves the file at the same time, `change` is called again with the new content.
    pub(crate) fn update<E: From<RegistryError>>(
        paths: &Paths,
        change: impl Fn(&Self) -> Result<Changed, E>,
    ) -> Result<Self, E> {
        let path = paths.models_file();
        let read = || match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(RegistryError::Read {
                path: path.clone(),
                source,
            }),
        };
        let write = |source| RegistryError::Write {
            path: path.clone(),
            source,
        };
        for _ in 0..MAX_TRIES {
            let before = read()?;
            let current = match &before {
                Some(bytes) => Self::from_bytes(&path, bytes)?,
                // Without the import, a new file would hide the models of the terminal commands.
                None if paths.zsh_list().exists() => {
                    let source = io::ErrorKind::NotFound.into();
                    return Err(RegistryError::Read { path, source }.into());
                }
                None => Self::default(),
            };
            current.validate().map_err(RegistryError::from)?;
            let changed = change(&current)?;
            let registry = &changed.registry;
            registry.validate().map_err(RegistryError::from)?;
            if *registry == current {
                return Ok(changed.registry);
            }
            let is_untouched = |text: &&FormerText| {
                before.as_ref() == Some(&text.after) && changed.fits(&path, text)
            };
            let former = changed.former_text.as_ref().filter(is_untouched);
            let text = match (&before, former) {
                (_, Some(former)) => former.before.clone(),
                (Some(bytes), None) => rewrite(&path, bytes, &current, &changed)?.into_bytes(),
                (None, None) => registry.to_text()?.into_bytes(),
            };
            fs::create_dir_all(&paths.app_support).map_err(write)?;
            let pending = Pending::create(&path, &text, None).map_err(write)?;
            if let Some(bytes) = &before
                && registry.has_splash()
                && !current.has_splash()
            {
                keep_before_splash(&path, bytes)?;
            }
            if read()? == before {
                pending.commit().map_err(write)?;
                return Ok(changed.registry);
            }
        }
        Err(write(io::Error::other("another program keeps changing the file")).into())
    }

    fn has_splash(&self) -> bool {
        let mut entries = self.entries.iter();
        entries.any(|entry| matches!(entry.runner, Runner::Splash { .. }))
    }

    fn to_text(&self) -> Result<String, RegistryError> {
        Ok(toml::to_string_pretty(&ListFile {
            version: VERSION,
            default: self.default_key.clone(),
            models: self.entries.iter().map(EntryFile::from).collect(),
        })?)
    }

    pub fn validate(&self) -> Result<(), InvalidEntry> {
        let mut keys = HashSet::new();
        for entry in &self.entries {
            entry.validate()?;
            if !keys.insert(entry.key.as_str()) {
                return Err(InvalidEntry::DuplicateKey(entry.key.clone()));
            }
        }
        match &self.default_key {
            Some(key) if !keys.contains(key.as_str()) => {
                Err(InvalidEntry::UnknownDefault(key.clone()))
            }
            _ => Ok(()),
        }
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.key == key)
    }

    /// All entries that start this model. There can be several with different flags.
    pub fn entries_for(&self, model: &Model) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|entry| entry.starts(model))
    }
}

/// Stores the list next to itself before the first entry for Splash is in it. Replaces an older copy:
/// without an entry for Splash, the present list is the better way back.
fn keep_before_splash(path: &Path, content: &[u8]) -> Result<(), RegistryError> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{BEFORE_SPLASH}"));
    let copy = path.with_file_name(name);
    atomic_file::write(&copy, content).map_err(|source| RegistryError::Write { path: copy, source })
}

/// The text of the file after a change. Only the changed parts are written again.
fn rewrite(
    path: &Path,
    before: &[u8],
    old: &Registry,
    changed: &Changed,
) -> Result<String, RegistryError> {
    let damaged = |message: &str| RegistryError::Damaged {
        path: path.to_owned(),
        message: message.to_owned(),
    };
    let new = &changed.registry;
    let text = str::from_utf8(before).map_err(|error| damaged(&error.to_string()))?;
    let mut document: DocumentMut = text
        .parse()
        .map_err(|error: toml_edit::TomlError| damaged(&error.to_string()))?;
    if new.default_key != old.default_key {
        match &new.default_key {
            Some(key) => set(document.as_table_mut(), "default", toml_edit::value(key)),
            None => {
                document.remove("default");
            }
        }
    }
    // Where each entry was before
    let former_key = |key: &str| {
        let renamed = &changed.renamed;
        match renamed.iter().find(|(_, to)| to == key) {
            Some((from, _)) => Some(from.clone()),
            // Another entry had this key before.
            None if renamed.iter().any(|(from, _)| from == key) => None,
            None => Some(key.to_owned()),
        }
    };
    let positions: Vec<Option<usize>> = new
        .entries
        .iter()
        .map(|entry| {
            let former = former_key(&entry.key)?;
            old.entries.iter().position(|other| other.key == former)
        })
        .collect();

    let is_in_place = positions.len() == old.entries.len()
        && (positions.iter().enumerate()).all(|(index, position)| *position == Some(index));
    let changes = || old.entries.iter().zip(&new.entries).enumerate();
    match document.get_mut("models") {
        Some(Item::ArrayOfTables(tables)) if is_in_place => {
            for (index, (old, new)) in changes() {
                if let Some(table) = tables.get_mut(index) {
                    set_fields(table, old, new)?;
                }
            }
        }
        // `models = [{key = …}]`, which only people write
        Some(Item::Value(toml_edit::Value::Array(array))) if is_in_place => {
            for (index, (old, new)) in changes() {
                let table = array.get_mut(index).and_then(|v| v.as_inline_table_mut());
                if let Some(table) = table {
                    set_fields(table, old, new)?;
                }
            }
        }
        _ => {
            let former = match document.remove("models") {
                Some(Item::ArrayOfTables(tables)) => tables,
                _ if old.entries.is_empty() => ArrayOfTables::new(),
                _ => return Err(damaged("the list cannot be changed without its comments")),
            };
            let mut tables = ArrayOfTables::new();
            for (position, entry) in positions.into_iter().zip(&new.entries) {
                let known = position.and_then(|index| Some((former.get(index)?, index)));
                let mut table = match known {
                    Some((table, index)) => {
                        let mut table = table.clone();
                        set_fields(&mut table, &old.entries[index], entry)?;
                        table
                    }
                    None => {
                        let mut table = to_table(entry)?;
                        // A comment at the end of the file stays in front of the new entry.
                        let end = document.trailing().as_str().unwrap_or_default().to_owned();
                        let line = if end.is_empty() || end.ends_with('\n') {
                            "\n"
                        } else {
                            "\n\n"
                        };
                        table.decor_mut().set_prefix(end + line);
                        document.set_trailing("");
                        table
                    }
                };
                // Tables are written in the order of these numbers.
                table.set_position(Some(tables.len() as isize + 1));
                tables.push(table);
            }
            document.insert("models", Item::ArrayOfTables(tables));
        }
    }
    let text = document.to_string();
    // The file may be written by hand in a way that this does not expect. Then it stays as it is.
    if Registry::from_bytes(path, text.as_bytes())? != *new {
        return Err(damaged(
            "the entry cannot be changed without changing others",
        ));
    }
    Ok(text)
}

/// The entry as `to_string_pretty` writes it
fn to_table(entry: &Entry) -> Result<Table, RegistryError> {
    let block = NewEntryFile {
        models: [EntryFile::from(entry)],
    };
    let document = toml::to_string_pretty(&block)?.parse::<DocumentMut>();
    let table = document.ok().and_then(|document| {
        let tables = document.get("models")?.as_array_of_tables()?;
        tables.get(0).cloned()
    });
    // Cannot happen, because the text was written just now. The check at the end would find it.
    Ok(table.unwrap_or_default())
}

fn set_fields(table: &mut dyn TableLike, old: &Entry, new: &Entry) -> Result<(), RegistryError> {
    if old == new {
        return Ok(());
    }
    let (old, new) = (to_table(old)?, to_table(new)?);
    let text = |table: &Table, name: &str| table.get(name).map(Item::to_string);
    for name in FIELDS {
        if text(&old, name) == text(&new, name) {
            continue;
        }
        match new.get(name) {
            Some(item) => set(table, name, item.clone()),
            None => {
                table.remove(name);
            }
        }
    }
    Ok(())
}

/// Keeps the spaces and the comment around the old value.
fn set(table: &mut dyn TableLike, name: &str, mut item: Item) {
    let old = table.get(name).and_then(Item::as_value);
    if let (Some(old), Some(new)) = (old, item.as_value_mut()) {
        *new.decor_mut() = old.decor().clone();
    }
    match table.get_mut(name) {
        Some(place) => *place = item,
        None => {
            table.insert(name, item);
        }
    }
}

/// The rule for [`Entry::key`]
pub fn is_valid_key(key: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    // A hyphen at the start would look like an option: `llm-start -l` lists the models.
    key.bytes().next().is_some_and(allowed)
        && key.bytes().all(|b| allowed(b) || b"._-".contains(&b))
}

impl Entry {
    pub(crate) fn validate(&self) -> Result<(), InvalidEntry> {
        let key = || self.key.clone();
        if !is_valid_key(&self.key) {
            return Err(InvalidEntry::Key(key()));
        }
        if self.context == 0 {
            return Err(InvalidEntry::Context { key: key() });
        }
        let splits = |c: char| c.is_whitespace() || c.is_control();
        if let Some(flag) = self
            .extra_flags
            .iter()
            .find(|flag| flag.is_empty() || flag.contains(splits))
        {
            return Err(InvalidEntry::Flag {
                key: key(),
                flag: flag.clone(),
            });
        }
        let runner = match &self.runner {
            Runner::LlamaCpp { file } | Runner::Splash { file } => file.to_str(),
            Runner::LmStudio { lms_key } => Some(lms_key.as_str()),
        };
        // No program argument and no path can contain a zero byte.
        let texts = [
            runner,
            Some(&self.alias),
            Some(&self.description),
            Some(&self.notes),
        ];
        if texts
            .iter()
            .any(|text| text.is_none_or(|t| t.contains('\0')))
        {
            return Err(InvalidEntry::Text { key: key() });
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    pub fn entry(key: &str) -> Entry {
        Entry {
            key: key.into(),
            runner: Runner::LlamaCpp {
                file: "/models/a.gguf".into(),
            },
            alias: format!("{key}-alias"),
            context: 65_536,
            extra_flags: Vec::new(),
            description: String::new(),
            notes: String::new(),
        }
    }

    fn example() -> Registry {
        Registry {
            default_key: Some("b.2".into()),
            entries: vec![
                Entry {
                    extra_flags: vec!["-fa".into(), "on".into()],
                    description: "9B dense · \"schnell\"".into(),
                    notes: "Zeile 1\n\n  C:\\path '''x''' \"\"\"y\"\"\"\ttab\r\nend".into(),
                    ..entry("zz-1")
                },
                Entry {
                    runner: Runner::LmStudio {
                        lms_key: "google/gemma-4".into(),
                    },
                    ..entry("b.2")
                },
                entry("a_3"),
            ],
        }
    }

    fn temp_paths() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        (root, paths)
    }

    fn load_text(text: &str) -> Result<Option<Registry>, RegistryError> {
        let (_root, paths) = temp_paths();
        fs::create_dir_all(&paths.app_support).unwrap();
        fs::write(paths.models_file(), text).unwrap();
        let result = Registry::load(&paths);
        // Whatever is wrong with the file, it stays as it is.
        assert_eq!(fs::read_to_string(paths.models_file()).unwrap(), text);
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 1);
        result
    }

    #[test]
    fn round_trip_keeps_order_and_texts() {
        let (_root, paths) = temp_paths();
        assert_eq!(Registry::load(&paths).unwrap(), None);
        for registry in [example(), Registry::default()] {
            registry.save(&paths).unwrap();
            assert_eq!(Registry::load(&paths).unwrap(), Some(registry));
        }
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 1);
    }

    #[test]
    fn the_file_is_readable_for_humans() {
        let (_root, paths) = temp_paths();
        let registry = Registry {
            default_key: Some("a".into()),
            entries: vec![Entry {
                extra_flags: vec!["-fa".into()],
                notes: "one\ntwo".into(),
                ..entry("a")
            }],
        };
        registry.save(&paths).unwrap();
        let expected = r#"version = 1
default = "a"

[[models]]
key = "a"
runner = "llama_cpp"
file = "/models/a.gguf"
alias = "a-alias"
context = 65536
extra_flags = ["-fa"]
description = ""
notes = """
one
two"""
"#;
        let text = fs::read_to_string(paths.models_file()).unwrap();
        assert_eq!(text, expected);
    }

    #[test]
    fn invalid_entries_are_neither_saved_nor_loaded() {
        let with = |change: &dyn Fn(&mut Entry)| {
            let mut entry = entry("a");
            change(&mut entry);
            Registry {
                default_key: None,
                entries: vec![entry],
            }
        };
        let flag = |flag: &str| with(&|entry| entry.extra_flags = vec!["-x".into(), flag.into()]);
        let key = |key: &str| with(&|entry| entry.key = key.into());
        let file = |bytes: &[u8]| {
            let file = PathBuf::from(OsStr::from_bytes(bytes));
            with(&|entry| entry.runner = Runner::LlamaCpp { file: file.clone() })
        };
        let duplicate = Registry {
            default_key: None,
            entries: vec![entry("a"), entry("b"), entry("a")],
        };
        let unknown_default = Registry {
            default_key: Some("b".into()),
            entries: vec![entry("a")],
        };
        let invalid = [
            duplicate,
            unknown_default,
            key(""),
            key("Qwen"),
            key("a b"),
            key("a]"),
            key("$(id)"),
            key("ü"),
            key("-l"),
            key(".a"),
            flag(""),
            flag("a b"),
            flag("a\tb"),
            flag("a\nb"),
            flag("a\u{a0}b"),
            with(&|entry| entry.context = 0),
            with(&|entry| entry.alias = "a\0b".into()),
            with(&|entry| entry.notes = "a\0b".into()),
            file(b"/a\0b"),
            file(b"/a\xff"),
        ];
        for registry in invalid {
            let (_root, paths) = temp_paths();
            example().save(&paths).unwrap();
            let error = registry.save(&paths).unwrap_err();
            assert!(matches!(error, RegistryError::Invalid(_)), "{error}");
            // The old list is still there.
            assert_eq!(Registry::load(&paths).unwrap(), Some(example()));
        }

        let twice = "version = 1\n".to_owned()
            + &"[[models]]\nkey = \"a\"\nrunner = \"llama_cpp\"\nfile = \"/a\"\nalias = \"a\"\ncontext = 1\n".repeat(2);
        assert!(matches!(
            load_text(&twice),
            Err(RegistryError::Invalid(InvalidEntry::DuplicateKey(_)))
        ));
    }

    fn mlx(lms_key: &str, context: u64) -> Entry {
        Entry::for_lm_studio(lms_key, context, &["b", "b-2"])
    }

    #[test]
    fn a_new_entry_for_lm_studio() {
        for (lms_key, key) in [
            ("qwen/qwen3-vl-8b", "qwen3-vl-8b"),
            ("Community/Gemma 4 (QAT)@4bit", "gemma-4--qat--4bit"),
            ("maker/-x", "x"),
            ("maker/ü", "mlx"),
            ("a/b", "b-3"),
        ] {
            let entry = mlx(lms_key, 65_536);
            assert_eq!((&*entry.key, &*entry.alias), (key, key));
            assert_eq!(entry.model_name(), format!("llm-manager/{key}"));
            entry.validate().unwrap();
        }
        assert_eq!(entry("a").model_name(), "a-alias");
    }

    #[test]
    fn a_new_entry_for_llama_cpp() {
        let file = Path::new("/models/Ornith-1.5-35B-Q4_K_M.gguf");
        let entry = Entry::for_llama_cpp(file, "Ornith 1.5 35B", 65_536, &["a"]);
        assert_eq!(
            (&*entry.key, &*entry.alias),
            ("ornith-1.5-35b", "ornith-1.5-35b")
        );
        assert_eq!(entry.extra_flags, ["--cache-ram", "1024"]);
        assert_eq!(entry.runner, Runner::LlamaCpp { file: file.into() });
        assert_eq!(entry.context, 65_536);
        entry.validate().unwrap();
        let taken = ["gguf", "gguf-2"];
        let entry = Entry::for_llama_cpp(file, "ü", 1, &taken);
        assert_eq!(entry.key, "gguf-3");
    }

    /// Applies the edit to a file and returns the new text and list.
    fn edited(text: &str, edit: &Edit) -> (String, Registry) {
        let (_root, paths) = temp_paths();
        fs::create_dir_all(&paths.app_support).unwrap();
        fs::write(paths.models_file(), text).unwrap();
        let registry = Registry::update(&paths, |current| {
            edit.apply(current)
                .map_err(|error| panic_free(&paths, &error))
        })
        .unwrap();
        assert_eq!(Registry::load(&paths).unwrap(), Some(registry.clone()));
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 1);
        let text = fs::read_to_string(paths.models_file()).unwrap();
        (text, registry)
    }

    fn panic_free(paths: &Paths, error: &EditError) -> RegistryError {
        RegistryError::Damaged {
            path: paths.models_file(),
            message: error.to_string(),
        }
    }

    fn in_splash(key: &str) -> Entry {
        Entry {
            runner: Runner::Splash {
                file: "/models/s.gguf".into(),
            },
            extra_flags: vec!["--max-memory".into(), "18G".into()],
            ..entry(key)
        }
    }

    #[test]
    fn an_entry_for_splash() {
        let (_root, paths) = temp_paths();
        let registry = Registry {
            default_key: Some("s".into()),
            entries: vec![entry("a"), in_splash("s")],
        };
        registry.save(&paths).unwrap();
        assert_eq!(Registry::load(&paths).unwrap(), Some(registry));
        let text = fs::read_to_string(paths.models_file()).unwrap();
        assert!(text.contains("runner = \"splash\"\nfile = \"/models/s.gguf\"\nalias"));

        let entry = in_splash("s");
        assert_eq!(entry.model_name(), "s-alias");
        assert!(entry.is_file_missing() && !entry.runner.is_for_llm_start());
        let changed = |from: &str, to: &str| load_text(&text.replace(from, to));
        for wrong in [
            changed("file = \"/models/s.gguf\"", "lms_key = \"s\""),
            changed("file = \"/models/s.gguf\"", ""),
            changed(
                "file = \"/models/s.gguf\"",
                "file = \"/a\"\nlms_key = \"s\"",
            ),
        ] {
            assert!(matches!(wrong, Err(RegistryError::Damaged { .. })));
        }
    }

    /// LlmManager 1.0.0 cannot read a list with Splash, so the one from before stays there.
    #[test]
    fn the_list_from_before_splash_is_kept() {
        let (_root, paths) = temp_paths();
        fs::create_dir_all(&paths.app_support).unwrap();
        fs::write(paths.models_file(), BY_HAND).unwrap();
        let copy = paths.app_support.join("models.toml.before-splash");
        let edit = |edit: Edit| {
            Registry::update(&paths, |current| {
                edit.apply(current)
                    .map_err(|error| panic_free(&paths, &error))
            })
            .unwrap();
            fs::read_to_string(paths.models_file()).unwrap()
        };
        let add = |entry: Entry| Edit::Add {
            entry,
            is_default: false,
        };
        let before = edit(add(entry("new")));
        assert!(!copy.exists());

        let text = edit(add(in_splash("s")));
        assert_eq!(fs::read_to_string(&copy).unwrap(), before);
        // Everything that was there is still there, byte for byte.
        assert!(text.starts_with(&before));
        edit(add(in_splash("s2")));
        edit(Edit::Remove(in_splash("s")));
        assert_eq!(fs::read_to_string(&copy).unwrap(), before);

        // Without Splash, the newer list is the better way back.
        edit(Edit::Remove(in_splash("s2")));
        let newer = edit(add(entry("newer")));
        edit(add(in_splash("s")));
        assert_eq!(fs::read_to_string(&copy).unwrap(), newer);
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 2);
    }

    const BY_HAND: &str = r#"# my models
default = 'a' # good
version = 1

# the fast one
[[models]]
key = 'a' # short
runner = "llama_cpp"
file = "/a.gguf"
alias = 'a'
context   =   65_536 # tokens

# the slow one
[[models]]
key = "b"
runner = "llama_cpp"
file = "/b.gguf"
alias = "b"
context = 1
extra_flags = [
    "-x", # why
]
# end
"#;

    fn by_hand() -> Registry {
        let path = Path::new("/models.toml");
        Registry::from_bytes(path, BY_HAND.as_bytes()).unwrap()
    }

    #[test]
    fn a_change_keeps_the_rest_of_the_file() {
        let [a, b] = &by_hand().entries[..] else {
            panic!()
        };
        let after = Entry {
            key: "a2".into(),
            context: 8192,
            description: "new".into(),
            ..a.clone()
        };
        let (text, registry) = edited(
            BY_HAND,
            &Edit::Change {
                before: a.clone(),
                after: after.clone(),
                is_default: false,
            },
        );
        let expected = BY_HAND
            .replace("default = 'a'", "default = \"a2\"")
            .replace("key = 'a'", "key = \"a2\"")
            .replace(
                "65_536 # tokens\n",
                "8192 # tokens\ndescription = \"new\"\n",
            );
        assert_eq!(text, expected);
        assert_eq!(registry.entries, [after, b.clone()]);

        // An entry takes its comments along, wherever it goes.
        let (text, registry) = edited(BY_HAND, &Edit::MoveDown("a".into()));
        assert_eq!(registry.entries, [b.clone(), a.clone()]);
        let (slow, fast) = (text.find("# the slow one"), text.find("# the fast one"));
        assert!(slow.unwrap() < fast.unwrap(), "{text}");
        for line in BY_HAND.lines() {
            assert!(text.contains(line), "{line}");
        }
        assert_eq!(edited(&text, &Edit::MoveUp("a".into())).1, by_hand());

        // At the end of the list, nothing happens.
        for edit in [
            Edit::MoveUp("a".into()),
            Edit::MoveDown("b".into()),
            Edit::MakeDefault("a".into()),
        ] {
            assert_eq!(edited(BY_HAND, &edit).0, BY_HAND, "{edit:?}");
        }

        let (text, _) = edited(BY_HAND, &Edit::Remove(b.clone()));
        assert!(text.contains("# the fast one") && !text.contains("# the slow one"));
        assert!(text.contains("# end"), "{text}");
        let (text, registry) = edited(
            BY_HAND,
            &Edit::Add {
                entry: entry("c"),
                is_default: true,
            },
        );
        assert!(text.starts_with(&BY_HAND.replace("default = 'a'", "default = \"c\"")));
        assert_eq!(registry.default_key.as_deref(), Some("c"));
        assert_eq!(registry.entries.len(), 3);
    }

    #[test]
    fn edits_that_do_not_fit() {
        let list = by_hand();
        let [a, b] = &list.entries[..] else { panic!() };
        let other = Entry {
            description: "changed by somebody else".into(),
            ..a.clone()
        };
        let change = |before: &Entry, key: &str| Edit::Change {
            before: before.clone(),
            after: Entry {
                key: key.into(),
                ..before.clone()
            },
            is_default: false,
        };
        let add = Edit::Add {
            entry: a.clone(),
            is_default: false,
        };
        let meanwhile = EditError::ChangedMeanwhile;
        for (edit, error) in [
            (change(&other, "a"), &meanwhile),
            (change(&entry("gone"), "x"), &meanwhile),
            (Edit::Remove(other), &meanwhile),
            (Edit::MoveUp("gone".into()), &meanwhile),
            (Edit::MakeDefault("gone".into()), &meanwhile),
            (change(a, "b"), &EditError::KeyTaken("b".into())),
            (add, &EditError::KeyTaken("a".into())),
            (Edit::Remove(a.clone()), &EditError::IsDefault("a".into())),
        ] {
            assert_eq!(edit.apply(&list).as_ref(), Err(error), "{edit:?}");
        }
        // The last entry can go, although no other one can become the default.
        let list = edited(BY_HAND, &Edit::Remove(b.clone())).1;
        let empty = Edit::Remove(a.clone()).apply(&list).unwrap().registry;
        assert_eq!(empty, Registry::default());
        // The first entry is the default without a question.
        let first = Edit::Add {
            entry: a.clone(),
            is_default: false,
        };
        let list = first.apply(&empty).unwrap().registry;
        assert_eq!(list.default_key.as_deref(), Some("a"));
    }

    #[test]
    fn a_downloaded_model_never_replaces_anything() {
        let add = |list: &Registry, name: &str, file: &str| {
            let entry = Entry::for_llama_cpp(Path::new(file), name, 65_536, &[]);
            Edit::AddDownloaded(entry).apply(list).unwrap().registry
        };
        // Not even the default of an empty list
        let one = add(&Registry::default(), "New-Q8_0", "/new.gguf");
        assert_eq!((one.default_key.as_deref(), one.entries.len()), (None, 1));
        assert_eq!(one.entries[0].key, "new-q8_0");
        // Another model with the same name
        let two = add(&one, "New-Q8_0", "/other/new.gguf");
        let keys = |list: &Registry| -> Vec<(String, String)> {
            let keys = list.entries.iter();
            keys.map(|e| (e.key.clone(), e.alias.clone())).collect()
        };
        let expected = ["new-q8_0", "new-q8_0-2"].map(|key| (key.to_owned(), key.to_owned()));
        assert_eq!(keys(&two), expected);
        // The same file again, whatever the user has made of its entry
        let mut changed = two.clone();
        changed.entries[1].key = "mine".into();
        changed.default_key = Some("mine".into());
        assert_eq!(add(&changed, "New-Q8_0", "/other/new.gguf"), changed);
        let three = add(&changed, "Third", "/third.gguf");
        assert_eq!(three.default_key.as_deref(), Some("mine"));
        assert_eq!(three.entries.len(), 3);
    }

    #[test]
    fn a_list_in_another_style() {
        let inline = r#"version = 1
models = [ # all
  { key = "a", runner = "llama_cpp", file = "/a", alias = "a", context = 1 }, # one
]
"#;
        let path = Path::new("/models.toml");
        let list = Registry::from_bytes(path, inline.as_bytes()).unwrap();
        let before = list.entries[0].clone();
        let change = Edit::Change {
            after: Entry {
                context: 2,
                ..before.clone()
            },
            before,
            is_default: false,
        };
        let (text, _) = edited(inline, &change);
        assert_eq!(text, inline.replace("context = 1", "context = 2"));

        // Anything that would lose a part of it is refused, and the file stays as it is.
        let (_root, paths) = temp_paths();
        fs::create_dir_all(&paths.app_support).unwrap();
        fs::write(paths.models_file(), inline).unwrap();
        let add = Edit::Add {
            entry: entry("b"),
            is_default: false,
        };
        let result = Registry::update(&paths, |current| {
            add.apply(current)
                .map_err(|error| panic_free(&paths, &error))
        });
        assert!(matches!(result, Err(RegistryError::Damaged { .. })));
        assert_eq!(fs::read_to_string(paths.models_file()).unwrap(), inline);
    }

    /// A second window saves between reading and writing.
    #[test]
    fn a_change_at_the_same_moment_is_not_lost() {
        let (_root, paths) = temp_paths();
        by_hand().save(&paths).unwrap();
        let calls = std::cell::Cell::new(0);
        let result = Registry::update(&paths, |current| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                let mut other = current.clone();
                other.entries[1].description = "from the other window".into();
                other.save(&paths).unwrap();
            }
            let mut mine = current.clone();
            mine.entries[0].description = "mine".into();
            Ok::<_, RegistryError>(mine.into())
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        assert_eq!(result.entries[0].description, "mine");
        assert_eq!(result.entries[1].description, "from the other window");
        assert_eq!(Registry::load(&paths).unwrap(), Some(result));

        // Never without an end
        let calls = std::cell::Cell::new(0);
        let result = Registry::update(&paths, |current| {
            calls.set(calls.get() + 1);
            let mut other = current.clone();
            other.entries[1].description = format!("change {}", calls.get());
            other.save(&paths).unwrap();
            let mut mine = current.clone();
            mine.entries[0].description = "again".into();
            Ok::<_, RegistryError>(mine.into())
        });
        assert!(matches!(result, Err(RegistryError::Write { .. })));
        let list = Registry::load(&paths).unwrap().unwrap();
        assert_eq!(list.entries[0].description, "mine");
    }

    #[test]
    fn remembering_keeps_everything_else() {
        let (_root, paths) = temp_paths();
        fs::create_dir_all(&paths.app_support).unwrap();
        let before = r#"# my models
version = 1
default = 'a' # good

[[models]]
key = 'a'
runner = "llama_cpp"
file = "/context = 1"
alias = 'a'
context   =   65_536 # tokens
notes = '''
context = 1
'''
# end"#;
        fs::write(paths.models_file(), before).unwrap();
        let text = || fs::read_to_string(paths.models_file()).unwrap();

        let entry = mlx("qwen/qwen3-vl-8b", 65_536);
        Registry::remember(&paths, &entry).unwrap();
        let block = r#"

[[models]]
key = "qwen3-vl-8b"
runner = "lm_studio"
lms_key = "qwen/qwen3-vl-8b"
alias = "qwen3-vl-8b"
context = 65536
"#;
        let added = text();
        assert!(added.starts_with(&format!("{before}{block}")), "{added}");
        Registry::remember(&paths, &entry).unwrap();
        assert_eq!(text(), added);

        let smaller = Entry {
            context: 8192,
            ..entry
        };
        Registry::remember(&paths, &smaller).unwrap();
        assert_eq!(text(), added.replace("context = 65536", "context = 8192"));
        let first = Registry::load(&paths).unwrap().unwrap().entries.remove(0);
        let first = Entry {
            context: 9,
            ..first
        };
        Registry::remember(&paths, &first).unwrap();
        let expected = before.replace("65_536 # tokens", "9 # tokens");
        assert!(text().starts_with(&expected), "{}", text());
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 1);
    }

    #[test]
    fn remembering_without_a_usable_list() {
        let entry = mlx("a/x", 65_536);
        let (_root, paths) = temp_paths();
        let only = Registry {
            default_key: None,
            entries: vec![entry.clone()],
        };
        Registry::remember(&paths, &entry).unwrap();
        assert_eq!(Registry::load(&paths).unwrap().as_ref(), Some(&only));
        Registry::default().save(&paths).unwrap();
        Registry::remember(&paths, &entry).unwrap();
        assert_eq!(Registry::load(&paths).unwrap(), Some(only));

        // The list of the terminal commands was not imported yet.
        fs::remove_file(paths.models_file()).unwrap();
        fs::create_dir_all(paths.zsh_list().parent().unwrap()).unwrap();
        fs::write(paths.zsh_list(), "").unwrap();
        assert!(Registry::remember(&paths, &entry).is_err());
        assert!(!paths.models_file().exists());

        // Damaged, and a list that cannot be continued at its end
        let inline = "version = 1\nmodels = [{key = 'a', runner = 'llama_cpp', file = '/a', \
                      alias = 'a', context = 1}]\n";
        for text in ["version = 1\nmodels = 5\n", inline] {
            fs::write(paths.models_file(), text).unwrap();
            let error = Registry::remember(&paths, &entry).unwrap_err();
            assert!(matches!(error, RegistryError::Damaged { .. }), "{error}");
            assert_eq!(fs::read_to_string(paths.models_file()).unwrap(), text);
        }
        // But its numbers can be changed.
        let bigger = Registry::load(&paths).unwrap().unwrap().entries.remove(0);
        let bigger = Entry {
            context: 2,
            ..bigger
        };
        Registry::remember(&paths, &bigger).unwrap();
        let text = fs::read_to_string(paths.models_file()).unwrap();
        assert_eq!(text, inline.replace("context = 1", "context = 2"));
    }

    #[test]
    fn a_newer_version_is_not_opened() {
        let text = "version = 2\nmodels = \"something new\"\n";
        assert!(matches!(
            load_text(text),
            Err(RegistryError::NewerVersion { found: 2, .. })
        ));
    }

    #[test]
    fn damaged_lists_are_errors() {
        let entry = "key = \"a\"\nalias = \"a\"\ncontext = 1\n";
        for text in [
            "",
            "version = ",
            "version = \"1\"\n",
            "version = 0\n",
            "version = 1\nfrom_somewhere_else = 1\n",
            &format!("version = 1\n[[models]]\n{entry}"),
            &format!("version = 1\n[[models]]\n{entry}runner = \"ollama\"\n"),
            &format!("version = 1\n[[models]]\n{entry}runner = \"llama_cpp\"\n"),
            &format!("version = 1\n[[models]]\n{entry}runner = \"lm_studio\"\nfile = \"/a\"\n"),
            &format!(
                "version = 1\n[[models]]\n{entry}runner = \"llama_cpp\"\nfile = \"/a\"\nx = 1\n"
            ),
        ] {
            let result = load_text(text);
            assert!(
                matches!(result, Err(RegistryError::Damaged { .. })),
                "{text}: {result:?}"
            );
        }
        let (_root, paths) = temp_paths();
        fs::create_dir_all(paths.models_file()).unwrap();
        assert!(matches!(
            Registry::load(&paths),
            Err(RegistryError::Read { .. })
        ));
    }

    #[test]
    fn missing_files() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.gguf");
        let mut entry = Entry {
            runner: Runner::LlamaCpp { file: file.clone() },
            ..entry("a")
        };
        assert!(entry.is_file_missing());
        fs::write(file, "x").unwrap();
        assert!(!entry.is_file_missing());
        entry.runner = Runner::LmStudio {
            lms_key: "x".into(),
        };
        assert!(!entry.is_file_missing());
    }
}
