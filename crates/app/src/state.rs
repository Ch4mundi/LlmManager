//! State shared by all screens, provided through context.

use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::paths::Paths;
use llm_core::settings::Settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Models,
    Find,
    Tests,
    Settings,
}

impl Screen {
    pub const ALL: [Self; 4] = [Self::Models, Self::Find, Self::Tests, Self::Settings];

    pub fn label(self, texts: &Texts) -> &'static str {
        match self {
            Self::Models => texts.nav_models,
            Self::Find => texts.nav_find,
            Self::Tests => texts.nav_tests,
            Self::Settings => texts.nav_settings,
        }
    }
}

/// Shown above the current screen. Not stored as text, so the message follows the language switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsProblem {
    Damaged,
    Unreadable,
    NotSaved,
}

impl SettingsProblem {
    pub fn text(self, texts: &Texts) -> &'static str {
        match self {
            Self::Damaged => texts.settings_damaged,
            Self::Unreadable => texts.settings_unreadable,
            Self::NotSaved => texts.settings_not_saved,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppState {
    paths: Signal<Paths>,
    settings: Signal<Settings>,
    pub screen: Signal<Screen>,
    pub problem: Signal<Option<SettingsProblem>>,
}

impl AppState {
    /// Call inside a component, because the signals belong to the component that creates them.
    pub fn load(paths: Paths) -> Self {
        let (settings, problem) = load_settings(&paths);
        Self {
            paths: Signal::new(paths),
            settings: Signal::new(settings),
            screen: Signal::new(Screen::Models),
            problem: Signal::new(problem),
        }
    }

    pub fn language(self) -> Language {
        self.settings.read().language
    }

    pub fn texts(self) -> &'static Texts {
        self.language().texts()
    }

    /// Switches all texts at once and saves the choice.
    pub fn set_language(self, language: Language) {
        self.change(|settings| settings.language = language);
    }

    pub fn knows_menu_bar(self) -> bool {
        self.settings.peek().knows_menu_bar
    }

    /// The user has read what happens when the window is closed.
    pub fn learn_menu_bar(self) {
        self.change(|settings| settings.knows_menu_bar = true);
    }

    pub fn knows_model_stays(self) -> bool {
        self.settings.peek().knows_model_stays
    }

    /// The user has read what happens to a model when the app is quit.
    pub fn learn_model_stays(self) {
        self.change(|settings| settings.knows_model_stays = true);
    }

    fn change(mut self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.peek().clone();
        change(&mut settings);
        if *self.settings.peek() == settings {
            return;
        }
        self.settings.set(settings);

        let saved = self.settings.peek().save(&self.paths.peek());
        match saved {
            Ok(()) => {
                if *self.problem.peek() == Some(SettingsProblem::NotSaved) {
                    self.problem.set(None);
                }
            }
            Err(error) => {
                error!("{error}");
                self.problem.set(Some(SettingsProblem::NotSaved));
            }
        }
    }
}

fn load_settings(paths: &Paths) -> (Settings, Option<SettingsProblem>) {
    let loaded = match Settings::load(paths, Language::system) {
        Ok(loaded) => loaded,
        Err(error) => {
            error!("{error}");
            let settings = Settings::defaults(Language::system());
            return (settings, Some(SettingsProblem::Unreadable));
        }
    };
    let problem = loaded.damaged.map(|kept| {
        warn!("settings file was damaged, kept as {}", kept.display());
        SettingsProblem::Damaged
    });
    info!("interface language: {}", loaded.settings.language.code());
    (loaded.settings, problem)
}
