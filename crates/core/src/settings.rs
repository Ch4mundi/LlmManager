//! The user's settings, stored as `settings.toml` in the app support folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::atomic_file;
use crate::i18n::Language;
use crate::paths::Paths;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Settings {
    pub language: Language,
    /// The user has read that closing the window leaves the app in the menu bar.
    pub knows_menu_bar: bool,
    /// The user has read that a model goes on running without the app.
    pub knows_model_stays: bool,
    /// Whether the user wants to close a program to free memory, by its id. Only where that is not
    /// what the app proposes. The last field, because TOML has tables after all single values.
    pub closes_programs: BTreeMap<String, bool>,
}

/// What a file may contain. Every field is optional, so a file from an older version with fewer
/// settings stays valid and is not mistaken for a damaged one.
#[derive(Deserialize)]
struct SettingsFile {
    language: Option<Language>,
    knows_menu_bar: Option<bool>,
    knows_model_stays: Option<bool>,
    closes_programs: Option<BTreeMap<String, bool>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Loaded {
    pub settings: Settings,
    /// Where a damaged settings file was moved to. The settings are defaults in this case.
    pub damaged: Option<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("cannot rename the damaged file {}: {source}", path.display())]
    KeepDamaged { path: PathBuf, source: io::Error },
    #[error("cannot write {}: {source}", path.display())]
    Write { path: PathBuf, source: io::Error },
    #[error("cannot convert the settings to TOML: {0}")]
    Convert(#[from] toml::ser::Error),
}

impl Settings {
    pub fn defaults(system_language: Language) -> Self {
        Self {
            language: system_language,
            knows_menu_bar: false,
            knows_model_stays: false,
            closes_programs: BTreeMap::new(),
        }
    }

    /// Reads the settings. `system_language` is only called when the file does not name a language.
    ///
    /// A damaged file is renamed to `settings.toml.broken` (replacing an older one of that name),
    /// so the user can still look at it. A file that exists but cannot be read is an error and
    /// stays where it is, because its content may be fine.
    pub fn load(
        paths: &Paths,
        system_language: impl FnOnce() -> Language,
    ) -> Result<Loaded, SettingsError> {
        let path = paths.settings_file();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Loaded {
                    settings: Self::defaults(system_language()),
                    damaged: None,
                });
            }
            Err(source) => return Err(SettingsError::Read { path, source }),
        };

        let parsed = str::from_utf8(&bytes)
            .ok()
            .and_then(|text| toml::from_str::<SettingsFile>(text).ok());
        match parsed {
            Some(file) => Ok(Loaded {
                settings: Self {
                    language: file.language.unwrap_or_else(system_language),
                    knows_menu_bar: file.knows_menu_bar.unwrap_or(false),
                    knows_model_stays: file.knows_model_stays.unwrap_or(false),
                    closes_programs: file.closes_programs.unwrap_or_default(),
                },
                damaged: None,
            }),
            None => Ok(Loaded {
                damaged: Some(keep_damaged(&path)?),
                settings: Self::defaults(system_language()),
            }),
        }
    }

    /// Only the language, for a message without the app. Changes nothing, also not a damaged file:
    /// it belongs to the copy of the app that is running.
    pub fn language(paths: &Paths, system_language: impl FnOnce() -> Language) -> Language {
        let file = fs::read_to_string(paths.settings_file()).ok();
        let file = file.and_then(|text| toml::from_str::<SettingsFile>(&text).ok());
        let language = file.and_then(|file| file.language);
        language.unwrap_or_else(system_language)
    }

    pub fn save(&self, paths: &Paths) -> Result<(), SettingsError> {
        let path = paths.settings_file();
        let text = toml::to_string_pretty(self)?;
        atomic_file::write(&path, text.as_bytes())
            .map_err(|source| SettingsError::Write { path, source })
    }
}

fn keep_damaged(path: &Path) -> Result<PathBuf, SettingsError> {
    let broken = path.with_added_extension("broken");
    match fs::rename(path, &broken) {
        Ok(()) => Ok(broken),
        Err(source) => Err(SettingsError::KeepDamaged {
            path: path.to_owned(),
            source,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths() -> (tempfile::TempDir, Paths) {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::under(root.path());
        (root, paths)
    }

    fn write_settings(paths: &Paths, content: &[u8]) {
        fs::create_dir_all(&paths.app_support).unwrap();
        fs::write(paths.settings_file(), content).unwrap();
    }

    fn not_needed() -> Language {
        panic!("the system language must not be asked for");
    }

    #[test]
    fn round_trip() {
        let (_root, paths) = temp_paths();
        for language in Language::ALL {
            let settings = Settings {
                knows_menu_bar: language == Language::German,
                knows_model_stays: language == Language::English,
                closes_programs: BTreeMap::from([
                    ("com.example.editor".to_owned(), false),
                    ("/opt/a folder/tool \"x\"".to_owned(), true),
                ]),
                ..Settings::defaults(language)
            };
            settings.save(&paths).unwrap();
            let loaded = Settings::load(&paths, not_needed).unwrap();
            assert_eq!(loaded.settings, settings);
            assert_eq!(loaded.damaged, None);
        }
    }

    #[test]
    fn missing_file_gives_the_system_language_and_writes_nothing() {
        let (_root, paths) = temp_paths();
        for language in Language::ALL {
            let loaded = Settings::load(&paths, || language).unwrap();
            assert_eq!(loaded.settings.language, language);
            assert_eq!(loaded.damaged, None);
        }
        assert!(!paths.app_support.exists());
    }

    #[test]
    fn damaged_file_is_kept_under_another_name() {
        let damaged: [&[u8]; 4] = [
            b"language = ",
            b"language = \"klingon\"\n",
            b"language = 7\n",
            b"\xff\xfe",
        ];
        for content in damaged {
            let (_root, paths) = temp_paths();
            write_settings(&paths, content);

            let loaded = Settings::load(&paths, || Language::German).unwrap();
            let broken = paths.app_support.join("settings.toml.broken");
            assert_eq!(loaded.settings.language, Language::German);
            assert_eq!(loaded.damaged.as_deref(), Some(broken.as_path()));
            assert_eq!(fs::read(&broken).unwrap(), content);
            assert!(!paths.settings_file().exists());

            // Saving and loading work normally afterwards.
            loaded.settings.save(&paths).unwrap();
            assert_eq!(Settings::load(&paths, not_needed).unwrap().damaged, None);
            assert_eq!(fs::read(&broken).unwrap(), content);
        }
    }

    #[test]
    fn missing_and_unknown_fields_are_not_damage() {
        let (_root, paths) = temp_paths();
        write_settings(&paths, b"");
        let loaded = Settings::load(&paths, || Language::German).unwrap();
        assert_eq!(loaded.settings.language, Language::German);
        assert_eq!(loaded.damaged, None);

        // What the first versions have written
        write_settings(&paths, b"language = \"en\"\n");
        let loaded = Settings::load(&paths, not_needed).unwrap();
        assert_eq!(loaded.settings, Settings::defaults(Language::English));
        assert_eq!(loaded.damaged, None);

        write_settings(&paths, b"language = \"en\"\nfrom_a_newer_version = true\n");
        let loaded = Settings::load(&paths, not_needed).unwrap();
        assert_eq!(loaded.settings.language, Language::English);
        assert_eq!(loaded.damaged, None);
    }

    #[test]
    fn asking_for_the_language_changes_nothing() {
        let (_root, paths) = temp_paths();
        assert_eq!(
            Settings::language(&paths, || Language::German),
            Language::German
        );
        assert!(!paths.app_support.exists());

        write_settings(&paths, b"language = \"en\"\n");
        assert_eq!(Settings::language(&paths, not_needed), Language::English);

        let damaged = b"language = \"klingon\"\n";
        write_settings(&paths, damaged);
        assert_eq!(
            Settings::language(&paths, || Language::German),
            Language::German
        );
        assert_eq!(fs::read(paths.settings_file()).unwrap(), damaged);
        assert_eq!(fs::read_dir(&paths.app_support).unwrap().count(), 1);
    }

    #[test]
    fn unreadable_file_is_an_error_and_stays() {
        let (_root, paths) = temp_paths();
        fs::create_dir_all(paths.settings_file()).unwrap();
        assert!(matches!(
            Settings::load(&paths, not_needed),
            Err(SettingsError::Read { .. })
        ));
        assert!(paths.settings_file().exists());
    }
}
