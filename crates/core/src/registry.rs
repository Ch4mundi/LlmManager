//! The app's own list of models that can be started, stored as `models.toml`.
//!
//! The terminal commands get a copy of it, see [`crate::export_zsh`]. All rules for values are
//! checked before saving and after loading, so the rest of the app can rely on them.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::atomic_file;
use crate::lm_studio::OWN_PREFIX;
use crate::model::Model;
use crate::paths::Paths;

const VERSION: u32 = 1;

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
}

impl Entry {
    /// Whether the file to start is gone. Such an entry stays in the list, because the file may
    /// only be on its way or on another disk. LM Studio knows its files itself.
    pub fn is_file_missing(&self) -> bool {
        match &self.runner {
            Runner::LlamaCpp { file } => !file.is_file(),
            Runner::LmStudio { .. } => false,
        }
    }

    /// For a model of LM Studio that has no entry yet. `taken` are the keys that already exist.
    pub fn for_lm_studio(lms_key: &str, context: u64, taken: &[&str]) -> Self {
        // `qwen/qwen3-vl-8b` becomes `qwen3-vl-8b`.
        let name = lms_key.rsplit('/').next().unwrap_or(lms_key);
        let name: String = name
            .to_lowercase()
            .chars()
            .map(|c| match c {
                'a'..='z' | '0'..='9' | '.' | '_' | '-' => c,
                _ => '-',
            })
            .collect();
        let name = name.trim_start_matches(['.', '_', '-']);
        let name = if name.is_empty() { "mlx" } else { name };
        let mut key = name.to_owned();
        let mut number = 2;
        while taken.contains(&key.as_str()) {
            key = format!("{name}-{number}");
            number += 1;
        }
        Self {
            alias: key.clone(),
            key,
            runner: Runner::LmStudio {
                lms_key: lms_key.to_owned(),
            },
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
            Runner::LlamaCpp { .. } => self.alias.clone(),
            Runner::LmStudio { .. } => format!("{OWN_PREFIX}{}", self.alias),
        }
    }

    pub fn starts(&self, model: &Model) -> bool {
        match &self.runner {
            Runner::LlamaCpp { file } => model.files.first().is_some_and(|f| f.path == *file),
            Runner::LmStudio { lms_key } => model.lms_key.as_ref() == Some(lms_key),
        }
    }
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

/// One entry in the way in which it is written at the end of the file
#[derive(Serialize)]
struct NewEntryFile {
    models: [EntryFile; 1],
}

/// Where the number behind `context` is in the text of the file.
fn context_range(text: &str, key: &str) -> Option<Range<usize>> {
    #[derive(Deserialize)]
    struct Places {
        models: Vec<Place>,
    }
    #[derive(Deserialize)]
    struct Place {
        key: String,
        context: toml::Spanned<u64>,
    }
    let places: Places = toml::from_str(text).ok()?;
    let place = places.models.into_iter().find(|place| place.key == key)?;
    Some(place.context.span())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RunnerName {
    LlamaCpp,
    LmStudio,
}

impl From<&Entry> for EntryFile {
    fn from(entry: &Entry) -> Self {
        let (runner, file, lms_key) = match &entry.runner {
            Runner::LlamaCpp { file } => (RunnerName::LlamaCpp, Some(file.clone()), None),
            Runner::LmStudio { lms_key } => (RunnerName::LmStudio, None, Some(lms_key.clone())),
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

    pub fn save(&self, paths: &Paths) -> Result<(), RegistryError> {
        self.validate()?;
        let file = ListFile {
            version: VERSION,
            default: self.default_key.clone(),
            models: self.entries.iter().map(EntryFile::from).collect(),
        };
        let text = toml::to_string_pretty(&file)?;
        let path = paths.models_file();
        atomic_file::write(&path, text.as_bytes())
            .map_err(|source| RegistryError::Write { path, source })
    }

    /// Saves the context of `entry`, or the whole entry if the list does not have it yet.
    ///
    /// Everything else in the file stays as it is, also comments, and changes that were made with
    /// an editor since the app has read it.
    pub fn remember(paths: &Paths, entry: &Entry) -> Result<(), RegistryError> {
        let path = paths.models_file();
        let mut registry = match Self::load(paths)? {
            Some(registry) => registry,
            // Without the import, a new file would hide the models of the terminal commands.
            None if paths.zsh_list().exists() => {
                let source = io::ErrorKind::NotFound.into();
                return Err(RegistryError::Read { path, source });
            }
            None => Self::default(),
        };
        let known = registry.entries.iter_mut().find(|e| e.key == entry.key);
        let is_new = match known {
            Some(known) if known.context == entry.context => return Ok(()),
            Some(known) => {
                known.context = entry.context;
                false
            }
            None => {
                registry.entries.push(entry.clone());
                true
            }
        };
        registry.validate()?;
        // There is no file yet, or one with an empty list, which cannot be continued.
        if is_new && registry.entries.len() == 1 {
            return registry.save(paths);
        }

        let mut text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(source) => return Err(RegistryError::Read { path, source }),
        };
        if is_new {
            let block = NewEntryFile {
                models: [EntryFile::from(entry)],
            };
            text.push_str(if text.ends_with('\n') { "\n" } else { "\n\n" });
            text.push_str(&toml::to_string_pretty(&block)?);
        } else if let Some(range) = context_range(&text, &entry.key) {
            text.replace_range(range, &entry.context.to_string());
        }
        // The file may be written by hand in a way that this does not expect. Then it stays as
        // it is.
        if Self::from_bytes(&path, text.as_bytes())? != registry {
            return Err(RegistryError::Damaged {
                path,
                message: "the entry cannot be changed without changing others".to_owned(),
            });
        }
        atomic_file::write(&path, text.as_bytes())
            .map_err(|source| RegistryError::Write { path, source })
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

impl Entry {
    fn validate(&self) -> Result<(), InvalidEntry> {
        let key = || self.key.clone();
        let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        // A hyphen at the start would look like an option: `llm-start -l` lists the models.
        let valid_key = self.key.bytes().next().is_some_and(allowed)
            && self.key.bytes().all(|b| allowed(b) || b"._-".contains(&b));
        if !valid_key {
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
            Runner::LlamaCpp { file } => file.to_str(),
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
