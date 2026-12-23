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

    pub models_about: &'static str,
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
}

pub const DE: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Modelle",
    nav_find: "Finden",
    nav_tests: "Tests",
    nav_settings: "Einstellungen",

    models_about: "Alle Modelle auf diesem Mac, mit Größe, Typ und der Einschätzung, ob sie in den Speicher passen.",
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
};

pub const EN: Texts = Texts {
    navigation: "Navigation",
    nav_models: "Models",
    nav_find: "Find",
    nav_tests: "Tests",
    nav_settings: "Settings",

    models_about: "All models on this Mac, with size, type and whether they fit into memory.",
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

    /// An estimated size, never without a word that says so: `etwa 19,4 GB` or `about 19.4 GB`.
    pub fn estimate(self, estimate: Estimate) -> String {
        let texts = self.texts();
        let (word, bytes) = match estimate.kind() {
            EstimateKind::About(bytes) => (texts.about, bytes),
            EstimateKind::AtMost(bytes) => (texts.at_most, bytes),
            EstimateKind::AtLeast(bytes) => (texts.at_least, bytes),
            EstimateKind::Unknown => return texts.unknown.to_owned(),
        };
        format!("{word} {}", self.size(bytes))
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
