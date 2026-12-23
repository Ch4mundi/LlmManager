//! German and English texts, and how numbers and sizes are written in each language.
//!
//! Every label is a field of [`Texts`], so a missing translation does not compile.

use serde::{Deserialize, Serialize};

use crate::memory::{Estimate, EstimateKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "de")]
    German,
    #[serde(rename = "en")]
    English,
}

pub struct Texts {
    pub navigation: &'static str,
    pub nav_models: &'static str,
    pub nav_find: &'static str,
    pub nav_tests: &'static str,
    pub nav_settings: &'static str,

    pub find_about: &'static str,
    pub tests_about: &'static str,
    pub later_phase: &'static str,

    pub language: &'static str,
    pub language_hint: &'static str,

    pub about: &'static str,
    pub at_most: &'static str,
    pub at_least: &'static str,
    pub unknown: &'static str,

    pub settings_damaged: &'static str,
    pub settings_unreadable: &'static str,
    pub settings_not_saved: &'static str,
    pub close: &'static str,

    pub refresh: &'static str,
    pub refreshing: &'static str,
    /// Number of models
    pub models: fn(usize) -> String,
    /// Takes the size of all models.
    pub used: fn(&str) -> String,
    /// Takes the free space of the disk.
    pub free: fn(&str) -> String,
    pub search: &'static str,
    pub all_sources: &'static str,
    pub all_verdicts: &'static str,
    pub source: &'static str,
    pub verdict: &'static str,
    pub sort: &'static str,
    pub by_name: &'static str,
    pub by_size: &'static str,
    pub by_verdict: &'static str,
    /// Below which conditions the verdicts are true: context and limit
    pub verdict_basis: fn(&str, &str) -> String,
    pub limit_unknown: &'static str,
    /// Shown and total number of models
    pub shown_of: fn(usize, usize) -> String,

    pub searching: &'static str,
    pub no_models: &'static str,
    pub searched_folders: &'static str,
    pub no_models_hint: &'static str,
    pub no_match: &'static str,
    pub reset_filters: &'static str,
    pub scan_failed: &'static str,
    pub scan_failed_hint: &'static str,

    pub unusable: &'static str,
    pub download_unfinished: &'static str,
    pub unreadable: &'static str,
    /// Missing numbers and count of all parts
    pub parts_missing: fn(&[u32], u32) -> String,
    pub weights_missing: &'static str,
    pub config_missing: &'static str,
    pub tokenizer_missing: &'static str,
    pub blobs_missing: fn(usize) -> String,
    /// Number and size of files that belong to no model
    pub unassigned: fn(usize, &str) -> String,
    pub scan_problems: fn(usize) -> String,
    pub link_ignored: &'static str,
    /// Keys of entries whose file is gone
    pub entries_without_file: fn(&str) -> String,

    pub list_imported: fn(usize) -> String,
    pub notice_no_entry: fn(&str) -> String,
    pub notice_not_in_order: fn(&str) -> String,
    pub notice_unknown_default: fn(&str) -> String,
    pub notice_state_file: fn(&str) -> String,
    pub list_damaged: &'static str,
    pub list_newer: &'static str,
    pub list_not_read: &'static str,
    pub list_not_saved: &'static str,
    pub list_not_imported: &'static str,
    pub list_problem_effect: &'static str,
    pub technical_details: &'static str,

    pub fits: &'static str,
    pub tight: &'static str,
    pub too_big: &'static str,
    pub verdict_unknown: &'static str,

    pub close_details: &'static str,
    pub show_in_finder: &'static str,
    pub show_failed: &'static str,
    pub copy_path: &'static str,
    pub path_copied: &'static str,
    pub copy_failed: &'static str,

    pub memory: &'static str,
    /// Need and limit
    pub need_of_limit: fn(&str, &str) -> String,
    pub fits_hint: &'static str,
    pub tight_hint: &'static str,
    pub too_big_hint: &'static str,
    pub why_not_ready: &'static str,
    pub why_missing_files: fn(&str) -> String,
    pub why_cache_type: &'static str,
    pub why_missing_values: &'static str,
    pub why_maybe_too_big: &'static str,
    pub why_no_limit: &'static str,
    pub context: &'static str,
    pub hermes_hint: &'static str,
    pub too_small_for_hermes: &'static str,
    pub flags_of: &'static str,
    pub calculated_with: fn(&str) -> String,
    pub weights: &'static str,
    pub context_cache: &'static str,
    pub working_space: &'static str,
    pub need: &'static str,
    pub gpu_limit: &'static str,
    pub gpu_limit_default: &'static str,
    pub stays_on_ssd: &'static str,
    pub not_measured: &'static str,

    pub model_list: &'static str,
    pub no_list_entry: &'static str,
    pub ollama_only_listed: &'static str,
    pub reading_list: &'static str,
    pub default_model: &'static str,
    pub file_missing: &'static str,
    pub alias: &'static str,
    pub extra_flags: &'static str,
    pub none: &'static str,
    pub notes: &'static str,

    pub about_model: &'static str,
    pub architecture: &'static str,
    pub max_context: &'static str,
    pub lms_key: &'static str,
    pub location: &'static str,

    pub files: &'static str,
    pub projector: &'static str,
    pub draft_model: &'static str,
    pub other_helper: &'static str,
    pub download_running: &'static str,
    /// Name of the model that owns the file
    pub belongs_to: fn(&str) -> String,
    pub also_used_by: fn(&str) -> String,
    /// Number and size
    pub small_files: fn(usize, &str) -> String,
}

/// `1 Datei`, `1.234 Dateien`
fn count(language: Language, number: usize, one: &str, many: &str) -> String {
    let word = if number == 1 { one } else { many };
    format!("{} {word}", language.number(number as u64))
}

fn number_list(numbers: &[u32]) -> String {
    let numbers: Vec<String> = numbers.iter().map(u32::to_string).collect();
    numbers.join(", ")
}

/// More part numbers than this are only counted.
const LISTED_PARTS: usize = 4;

pub const DE: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Modelle",
    nav_find: "Finden",
    nav_tests: "Tests",
    nav_settings: "Einstellungen",

    find_about: "Modelle auf Hugging Face suchen und herunterladen.",
    tests_about: "Geschwindigkeit und Werkzeugaufrufe der Modelle messen und vergleichen.",
    later_phase: "Kommt in einer späteren Phase.",

    language: "Sprache",
    language_hint: "Gilt sofort für die ganze App.",

    about: "etwa",
    at_most: "höchstens",
    at_least: "mindestens",
    unknown: "unbekannt",

    settings_damaged: "Die Einstellungsdatei war beschädigt. Sie liegt jetzt als settings.toml.broken im selben Ordner, und es gelten die Standardwerte.",
    settings_unreadable: "Die Einstellungen konnten nicht gelesen werden. Es gelten die Standardwerte.",
    settings_not_saved: "Die Einstellungen konnten nicht gespeichert werden. Die Änderung gilt nur bis zum Beenden der App.",
    close: "Schließen",

    refresh: "Aktualisieren",
    refreshing: "Wird aktualisiert …",
    models: |number| count(Language::German, number, "Modell", "Modelle"),
    used: |size| format!("{size} belegt"),
    free: |size| format!("{size} frei"),
    search: "Modelle durchsuchen",
    all_sources: "Alle Quellen",
    all_verdicts: "Alle Einschätzungen",
    source: "Quelle",
    verdict: "Einschätzung",
    sort: "Sortierung",
    by_name: "Nach Name",
    by_size: "Nach Größe",
    by_verdict: "Nach Einschätzung",
    verdict_basis: |context, limit| {
        format!("Einschätzung für {context} Kontext und {limit} Speicherlimit")
    },
    limit_unknown: "unbekanntes",
    shown_of: |shown, all| {
        let all = count(Language::German, all, "Modell", "Modellen");
        format!("{shown} von {all}")
    },

    searching: "Modelle werden gesucht …",
    no_models: "Keine Modelle gefunden",
    searched_folders: "In diesen Ordnern liegt noch kein Modell:",
    no_models_hint: "Lade ein Modell in LM Studio oder Ollama herunter und klicke dann auf „Aktualisieren“.",
    no_match: "Kein Modell passt zu Suche und Filtern",
    reset_filters: "Suche und Filter zurücksetzen",
    scan_failed: "Die Modelle konnten nicht gelesen werden",
    scan_failed_hint: "Prüfe, ob LlmManager auf diese Ordner zugreifen darf, und klicke dann auf „Aktualisieren“.",

    unusable: "Unvollständig oder beschädigt",
    download_unfinished: "Der Download ist nicht abgeschlossen",
    unreadable: "Eine Datei ist beschädigt oder nicht lesbar",
    parts_missing: |numbers, of| match numbers {
        [number] => format!("Teil {number} von {of} fehlt"),
        _ if numbers.len() <= LISTED_PARTS => {
            format!("Teile {} von {of} fehlen", number_list(numbers))
        }
        _ => format!("{} von {of} Teilen fehlen", numbers.len()),
    },
    weights_missing: "Gewichte fehlen",
    config_missing: "config.json fehlt",
    tokenizer_missing: "Tokenizer fehlt",
    blobs_missing: |number| match number {
        1 => "1 Datendatei fehlt oder ist unvollständig".to_owned(),
        _ => format!("{number} Datendateien fehlen oder sind unvollständig"),
    },
    unassigned: |number, size| {
        let files = count(Language::German, number, "Datei gehört", "Dateien gehören");
        format!("{files} zu keinem Modell ({size})")
    },
    scan_problems: |number| {
        let places = count(Language::German, number, "Stelle wurde", "Stellen wurden");
        format!("{places} nicht gelesen")
    },
    link_ignored: "Verknüpfung, wird nicht verfolgt",
    entries_without_file: |keys| format!("Einträge in der Modellliste ohne Datei: {keys}"),

    list_imported: |number| {
        let entries = count(Language::German, number, "Eintrag", "Einträge");
        format!("Die Modellliste ist angelegt: {entries} aus llm-models.zsh übernommen.")
    },
    notice_no_entry: |key| {
        format!("„{key}“ steht in LLM_ORDER, hat aber keine Datei. Der Eintrag fehlt jetzt.")
    },
    notice_not_in_order: |key| {
        format!("„{key}“ steht nicht in LLM_ORDER und kommt deshalb ans Ende.")
    },
    notice_unknown_default: |key| {
        format!("Das Standardmodell „{key}“ gibt es nicht. Jetzt ist keines festgelegt.")
    },
    notice_state_file: |path| {
        format!("LLM_STATE_FILE zeigt auf {path}. LlmManager nutzt den üblichen Ort.")
    },
    list_damaged: "Die Modellliste (models.toml) ist beschädigt. Sie wurde nicht verändert.",
    list_newer: "Die Modellliste (models.toml) stammt von einer neueren Version von LlmManager. Sie wurde nicht verändert.",
    list_not_read: "Die Modellliste (models.toml) konnte nicht gelesen werden.",
    list_not_saved: "Die Modellliste (models.toml) konnte nicht gespeichert werden.",
    list_not_imported: "Die Liste der Terminal-Befehle (llm-models.zsh) konnte nicht übernommen werden.",
    list_problem_effect: "Die Modelle werden trotzdem angezeigt, aber ohne Schlüssel, Extra-Flags und Notizen.",
    technical_details: "Technische Details",

    fits: "Passt",
    tight: "Knapp",
    too_big: "Zu groß",
    verdict_unknown: "Unbekannt",

    close_details: "Details schließen",
    show_in_finder: "Im Finder zeigen",
    show_failed: "Der Finder konnte die Datei nicht zeigen. Gibt es sie noch?",
    copy_path: "Pfad kopieren",
    path_copied: "Pfad kopiert",
    copy_failed: "Der Pfad konnte nicht kopiert werden.",

    memory: "Speicherbedarf",
    need_of_limit: |need, limit| format!("{need} von {limit}"),
    fits_hint: "Passt mit Reserve: Der Bedarf liegt bei höchstens 80 % des Limits.",
    tight_hint: "Passt nur mit wenig Reserve. Schließe vorher große Apps.",
    too_big_hint: "Das Modell braucht mehr Speicher, als die GPU nutzen darf.",
    why_not_ready: "Ohne vollständige und lesbare Dateien ist keine Einschätzung möglich.",
    why_missing_files: |files| {
        format!("Die Extra-Flags nennen eine Datei, die es nicht gibt: {files}")
    },
    why_cache_type: "Die Extra-Flags nennen einen unbekannten Zahlentyp für den Kontext-Cache.",
    why_missing_values: "Den Modelldateien fehlen Angaben, die für die Berechnung nötig sind.",
    why_maybe_too_big: "Bekannt ist nur die Obergrenze, und die liegt über dem Limit. Das Modell kann trotzdem passen.",
    why_no_limit: "Das Speicherlimit dieses Macs konnte nicht gelesen werden.",
    context: "Kontext",
    hermes_hint: "hermes braucht mindestens 64K.",
    too_small_for_hermes: "Zu klein für hermes, das mindestens 64K braucht.",
    flags_of: "Extra-Flags von",
    calculated_with: |key| format!("Gilt mit den Extra-Flags von {key}."),
    weights: "Gewichte",
    context_cache: "Kontext-Cache",
    working_space: "Arbeitsbereich",
    need: "Bedarf",
    gpu_limit: "Limit der GPU",
    gpu_limit_default: "Limit der GPU (Vorgabe von macOS)",
    stays_on_ssd: "Bleibt auf der SSD",
    not_measured: "Aus Dateigrößen und Modelldaten berechnet, nicht gemessen.",

    model_list: "Modellliste",
    no_list_entry: "Für dieses Modell gibt es noch keinen Eintrag.",
    ollama_only_listed: "Modelle von Ollama zeigt LlmManager nur an.",
    reading_list: "Die Modellliste wird gelesen …",
    default_model: "Standard",
    file_missing: "Datei fehlt",
    alias: "Alias",
    extra_flags: "Extra-Flags",
    none: "keine",
    notes: "Notizen",

    about_model: "Modell",
    architecture: "Architektur",
    max_context: "Maximaler Kontext",
    lms_key: "Name in LM Studio",
    location: "Ort",

    files: "Dateien",
    projector: "Projektor für Bilder und Ton",
    draft_model: "Entwurfsmodell für schnellere Ausgabe",
    other_helper: "Weitere Hilfsdatei",
    download_running: "Download nicht abgeschlossen",
    belongs_to: |model| format!("gehört zu {model}"),
    also_used_by: |models| format!("auch genutzt von {models}"),
    small_files: |number, size| {
        let files = count(Language::German, number, "kleine Datei", "kleine Dateien");
        format!("{files} ({size})")
    },
};

pub const EN: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Models",
    nav_find: "Find",
    nav_tests: "Tests",
    nav_settings: "Settings",

    find_about: "Search for models on Hugging Face and download them.",
    tests_about: "Measure and compare the speed and tool calling of your models.",
    later_phase: "Comes in a later phase.",

    language: "Language",
    language_hint: "Applies to the whole app right away.",

    about: "about",
    at_most: "at most",
    at_least: "at least",
    unknown: "unknown",

    settings_damaged: "The settings file was damaged. It is now called settings.toml.broken in the same folder, and the defaults apply.",
    settings_unreadable: "The settings could not be read. The defaults apply.",
    settings_not_saved: "The settings could not be saved. The change only lasts until you quit the app.",
    close: "Close",

    refresh: "Refresh",
    refreshing: "Refreshing …",
    models: |number| count(Language::English, number, "model", "models"),
    used: |size| format!("{size} used"),
    free: |size| format!("{size} free"),
    search: "Search models",
    all_sources: "All sources",
    all_verdicts: "All verdicts",
    source: "Source",
    verdict: "Verdict",
    sort: "Sort order",
    by_name: "By name",
    by_size: "By size",
    by_verdict: "By verdict",
    verdict_basis: |context, limit| {
        format!("Verdict for {context} context and {limit} memory limit")
    },
    limit_unknown: "an unknown",
    shown_of: |shown, all| {
        let all = count(Language::English, all, "model", "models");
        format!("{shown} of {all}")
    },

    searching: "Looking for models …",
    no_models: "No models found",
    searched_folders: "There is no model in these folders yet:",
    no_models_hint: "Download a model in LM Studio or Ollama, then click “Refresh”.",
    no_match: "No model matches the search and filters",
    reset_filters: "Reset search and filters",
    scan_failed: "The models could not be read",
    scan_failed_hint: "Check whether LlmManager may access these folders, then click “Refresh”.",

    unusable: "Incomplete or damaged",
    download_unfinished: "The download is not finished",
    unreadable: "A file is damaged or cannot be read",
    parts_missing: |numbers, of| match numbers {
        [number] => format!("Part {number} of {of} is missing"),
        _ if numbers.len() <= LISTED_PARTS => {
            format!("Parts {} of {of} are missing", number_list(numbers))
        }
        _ => format!("{} of {of} parts are missing", numbers.len()),
    },
    weights_missing: "Weights are missing",
    config_missing: "config.json is missing",
    tokenizer_missing: "Tokenizer is missing",
    blobs_missing: |number| match number {
        1 => "1 data file is missing or incomplete".to_owned(),
        _ => format!("{number} data files are missing or incomplete"),
    },
    unassigned: |number, size| {
        let files = count(Language::English, number, "file belongs", "files belong");
        format!("{files} to no model ({size})")
    },
    scan_problems: |number| {
        let places = count(Language::English, number, "place was", "places were");
        format!("{places} not read")
    },
    link_ignored: "link, not followed",
    entries_without_file: |keys| format!("Entries in the model list without a file: {keys}"),

    list_imported: |number| {
        let entries = count(Language::English, number, "entry", "entries");
        format!("The model list is set up: {entries} taken over from llm-models.zsh.")
    },
    notice_no_entry: |key| {
        format!("“{key}” is in LLM_ORDER but has no file. The entry was left out.")
    },
    notice_not_in_order: |key| {
        format!("“{key}” is not in LLM_ORDER and was therefore added at the end.")
    },
    notice_unknown_default: |key| {
        format!("The default model “{key}” does not exist. None is set now.")
    },
    notice_state_file: |path| {
        format!("LLM_STATE_FILE points to {path}. LlmManager uses the usual place.")
    },
    list_damaged: "The model list (models.toml) is damaged. It was not changed.",
    list_newer: "The model list (models.toml) is from a newer version of LlmManager. It was not changed.",
    list_not_read: "The model list (models.toml) could not be read.",
    list_not_saved: "The model list (models.toml) could not be saved.",
    list_not_imported: "The list of the terminal commands (llm-models.zsh) could not be taken over.",
    list_problem_effect: "The models are still shown, but without keys, extra flags and notes.",
    technical_details: "Technical details",

    fits: "Fits",
    tight: "Tight",
    too_big: "Too big",
    verdict_unknown: "Unknown",

    close_details: "Close details",
    show_in_finder: "Show in Finder",
    show_failed: "The Finder could not show the file. Does it still exist?",
    copy_path: "Copy path",
    path_copied: "Path copied",
    copy_failed: "The path could not be copied.",

    memory: "Memory needed",
    need_of_limit: |need, limit| format!("{need} of {limit}"),
    fits_hint: "Fits with room to spare: the need is at most 80% of the limit.",
    tight_hint: "Fits with little room to spare. Close big apps first.",
    too_big_hint: "The model needs more memory than the GPU may use.",
    why_not_ready: "No verdict is possible without complete and readable files.",
    why_missing_files: |files| format!("The extra flags name a file that does not exist: {files}"),
    why_cache_type: "The extra flags name an unknown number type for the context cache.",
    why_missing_values: "The model files lack values that the calculation needs.",
    why_maybe_too_big: "Only the upper bound is known, and it is above the limit. The model may still fit.",
    why_no_limit: "The memory limit of this Mac could not be read.",
    context: "Context",
    hermes_hint: "hermes needs at least 64K.",
    too_small_for_hermes: "Too small for hermes, which needs at least 64K.",
    flags_of: "Extra flags of",
    calculated_with: |key| format!("Applies with the extra flags of {key}."),
    weights: "Weights",
    context_cache: "Context cache",
    working_space: "Working space",
    need: "Need",
    gpu_limit: "GPU limit",
    gpu_limit_default: "GPU limit (macOS default)",
    stays_on_ssd: "Stays on the SSD",
    not_measured: "Calculated from file sizes and model data, not measured.",

    model_list: "Model list",
    no_list_entry: "There is no entry for this model yet.",
    ollama_only_listed: "LlmManager only lists the models of Ollama.",
    reading_list: "Reading the model list …",
    default_model: "Default",
    file_missing: "File missing",
    alias: "Alias",
    extra_flags: "Extra flags",
    none: "none",
    notes: "Notes",

    about_model: "Model",
    architecture: "Architecture",
    max_context: "Maximum context",
    lms_key: "Name in LM Studio",
    location: "Location",

    files: "Files",
    projector: "Projector for images and sound",
    draft_model: "Draft model for faster output",
    other_helper: "Other helper file",
    download_running: "Download not finished",
    belongs_to: |model| format!("belongs to {model}"),
    also_used_by: |models| format!("also used by {models}"),
    small_files: |number, size| {
        let files = count(Language::English, number, "small file", "small files");
        format!("{files} ({size})")
    },
};

impl Language {
    pub const ALL: [Self; 2] = [Self::German, Self::English];

    pub fn texts(self) -> &'static Texts {
        match self {
            Self::German => &DE,
            Self::English => &EN,
        }
    }

    /// The language's own name, the same in every interface language.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::German => "Deutsch",
            Self::English => "English",
        }
    }

    /// Code for `settings.toml` and the HTML `lang` attribute.
    pub fn code(self) -> &'static str {
        match self {
            Self::German => "de",
            Self::English => "en",
        }
    }

    /// German for `de`, `de-AT`, `de_DE.UTF-8` and so on, English for everything else.
    pub fn from_tag(tag: &str) -> Self {
        let primary = tag.split(['-', '_', '.']).next().unwrap_or_default();
        if primary.eq_ignore_ascii_case("de") {
            Self::German
        } else {
            Self::English
        }
    }

    /// The first language in the macOS settings.
    ///
    /// Environment variables such as `LANG` are no help: apps started from the Finder have none.
    pub fn system() -> Self {
        std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| Self::from_apple_languages(&String::from_utf8_lossy(&output.stdout)))
            .unwrap_or(Self::English)
    }

    /// Reads the first entry of a list as `defaults` prints it: `(\n    "de-DE",\n    "en-US"\n)`.
    fn from_apple_languages(list: &str) -> Self {
        let first = list
            .split(['(', ')', ',', '"'])
            .map(str::trim)
            .find(|part| !part.is_empty())
            .unwrap_or_default();
        Self::from_tag(first)
    }

    fn decimal_separator(self) -> char {
        match self {
            Self::German => ',',
            Self::English => '.',
        }
    }

    fn group_separator(self) -> char {
        match self {
            Self::German => '.',
            Self::English => ',',
        }
    }

    /// A whole number with thousands separators: `262.144` or `262,144`.
    pub fn number(self, value: u64) -> String {
        let digits = value.to_string();
        let mut text = String::with_capacity(digits.len() + digits.len() / 3);
        for (index, digit) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index).is_multiple_of(3) {
                text.push(self.group_separator());
            }
            text.push(digit);
        }
        text
    }

    /// A number with a fixed count of decimal places: `24,5` or `24.5`.
    pub fn decimal(self, value: f64, places: usize) -> String {
        format!("{value:.places$}").replace('.', &self.decimal_separator().to_string())
    }

    /// A size with one decimal place: `17,2 GB` or `17.2 GB`.
    ///
    /// Units are powers of 1000 like in the Finder and on Hugging Face, so 1 GB is 10^9 bytes.
    pub fn size(self, bytes: u64) -> String {
        const UNITS: [(&str, u128); 4] = [
            ("KB", 1_000),
            ("MB", 1_000_000),
            ("GB", 1_000_000_000),
            ("TB", 1_000_000_000_000),
        ];

        if bytes < 1000 {
            let unit = match self {
                Self::German => "Byte",
                Self::English if bytes == 1 => "byte",
                Self::English => "bytes",
            };
            return format!("{bytes} {unit}");
        }
        // Whole tenths instead of floating point: exact, and 999,960,000 bytes become 1.0 GB, not 1000.0 MB.
        let tenths = |factor: u128| (u128::from(bytes) * 10 + factor / 2) / factor;
        let (unit, factor) = UNITS
            .into_iter()
            .find(|&(_, factor)| tenths(factor) < 10_000)
            .unwrap_or(UNITS[UNITS.len() - 1]);
        let tenths = tenths(factor);
        let whole = u64::try_from(tenths / 10).unwrap_or(u64::MAX);
        format!(
            "{}{}{} {unit}",
            self.number(whole),
            self.decimal_separator(),
            tenths % 10
        )
    }

    /// The size of a context the way models are described: `64K`, `1M`, and `40,000` if it is not
    /// a multiple of 1024.
    pub fn context(self, tokens: u64) -> String {
        const K: u64 = 1024;
        const M: u64 = K * K;
        match tokens {
            0 => self.number(0),
            _ if tokens.is_multiple_of(M) => format!("{}M", self.number(tokens / M)),
            _ if tokens.is_multiple_of(K) => format!("{}K", self.number(tokens / K)),
            _ => self.number(tokens),
        }
    }

    /// An estimated size, never without a word that says so: `etwa 19,4 GB` or `about 19.4 GB`.
    pub fn estimate(self, estimate: Estimate) -> String {
        let texts = self.texts();
        let (word, bytes) = match estimate.kind() {
            EstimateKind::About(bytes) => (texts.about, bytes),
            EstimateKind::AtMost(bytes) => (texts.at_most, bytes),
            EstimateKind::AtLeast(bytes) => (texts.at_least, bytes),
            EstimateKind::Unknown => return texts.unknown.to_owned(),
        };
        // Four digits like in 860.7 MB would look measured, and the parts of a sum are easier to
        // compare in the same unit.
        let size = match bytes {
            50_000_000..1_000_000_000 => {
                // Whole tenths, so that rounding is the same as in `size`.
                let tenths = (bytes + 50_000_000) / 100_000_000;
                format!("{} GB", self.decimal(tenths as f64 / 10.0, 1))
            }
            _ => self.size(bytes),
        };
        format!("{word} {size}")
    }
}

#[cfg(test)]
mod tests {
    use super::Language::{English, German};
    use super::*;

    #[test]
    fn sizes_use_the_decimal_sign_of_the_language() {
        assert_eq!(German.size(17_214_963_808), "17,2 GB");
        assert_eq!(English.size(17_214_963_808), "17.2 GB");
    }

    #[test]
    fn size_units_and_rounding() {
        assert_eq!(English.size(0), "0 bytes");
        assert_eq!(English.size(1), "1 byte");
        assert_eq!(English.size(999), "999 bytes");
        assert_eq!(German.size(999), "999 Byte");
        assert_eq!(English.size(1_000), "1.0 KB");
        assert_eq!(English.size(11_520_000), "11.5 MB");
        assert_eq!(English.size(999_949_999), "999.9 MB");
        assert_eq!(English.size(999_950_000), "1.0 GB");
        assert_eq!(German.size(1_500_000_000_000), "1,5 TB");
        assert_eq!(German.size(u64::MAX), "18.446.744,1 TB");
    }

    #[test]
    fn estimates_are_never_shown_as_exact_sizes() {
        let about = Estimate::about(19_417_889_480);
        assert_eq!(German.estimate(about), "etwa 19,4 GB");
        assert_eq!(English.estimate(about), "about 19.4 GB");
        let at_most = about + Estimate::at_most(1_000_000_000);
        assert_eq!(German.estimate(at_most), "höchstens 20,4 GB");
        assert_eq!(English.estimate(at_most), "at most 20.4 GB");
        let at_least = about + Estimate::UNKNOWN;
        assert_eq!(German.estimate(at_least), "mindestens 19,4 GB");
        assert_eq!(English.estimate(at_least), "at least 19.4 GB");
        assert_eq!(German.estimate(Estimate::about(850_000_000)), "etwa 0,9 GB");
        assert_eq!(German.estimate(Estimate::about(999_999_999)), "etwa 1,0 GB");
        assert_eq!(
            English.estimate(Estimate::about(50_000_000)),
            "about 0.1 GB"
        );
        assert_eq!(
            English.estimate(Estimate::at_most(20_000_000)),
            "at most 20.0 MB"
        );
        assert_eq!(German.estimate(Estimate::UNKNOWN), "unbekannt");
        assert_eq!(English.estimate(Estimate::UNKNOWN), "unknown");
    }

    #[test]
    fn numbers() {
        assert_eq!(English.number(0), "0");
        assert_eq!(English.number(999), "999");
        assert_eq!(English.number(262_144), "262,144");
        assert_eq!(German.number(28_735_222_048), "28.735.222.048");
        assert_eq!(German.decimal(24.55, 1), "24,6");
        assert_eq!(English.decimal(-0.5, 2), "-0.50");
    }

    #[test]
    fn contexts() {
        assert_eq!(English.context(32_768), "32K");
        assert_eq!(English.context(262_144), "256K");
        assert_eq!(English.context(1_048_576), "1M");
        assert_eq!(German.context(40_000), "40.000");
        assert_eq!(German.context(0), "0");
    }

    #[test]
    fn counted_words() {
        assert_eq!((DE.models)(1), "1 Modell");
        assert_eq!((DE.models)(1234), "1.234 Modelle");
        assert_eq!((EN.models)(1), "1 model");
        assert_eq!((DE.shown_of)(4, 11), "4 von 11 Modellen");
        assert_eq!((DE.parts_missing)(&[2], 3), "Teil 2 von 3 fehlt");
        assert_eq!(
            (EN.parts_missing)(&[1, 2], 3),
            "Parts 1, 2 of 3 are missing"
        );
        assert_eq!(
            (DE.parts_missing)(&[1, 2, 3, 4, 5], 9),
            "5 von 9 Teilen fehlen"
        );
        assert_eq!(
            (EN.unassigned)(1, "2.0 GB"),
            "1 file belongs to no model (2.0 GB)"
        );
    }

    #[test]
    fn language_from_system_settings() {
        for tag in ["de", "de-DE", "de_AT.UTF-8", "DE"] {
            assert_eq!(Language::from_tag(tag), German, "{tag}");
        }
        for tag in ["en-US", "fr-FR", "den", ""] {
            assert_eq!(Language::from_tag(tag), English, "{tag}");
        }

        let german_first = "(\n    \"de-DE\",\n    \"en-US\"\n)\n";
        let english_first = "(\n    \"en-DE\",\n    \"de-DE\"\n)\n";
        let unquoted = "(\n    de,\n    en\n)\n";
        assert_eq!(Language::from_apple_languages(german_first), German);
        assert_eq!(Language::from_apple_languages(english_first), English);
        assert_eq!(Language::from_apple_languages(unquoted), German);
        assert_eq!(Language::from_apple_languages(""), English);
    }
}
