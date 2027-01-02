//! State shared by all screens, provided through context.

use dioxus::prelude::*;
use llm_core::i18n::{Language, Texts};
use llm_core::paths::Paths;
use llm_core::settings::Settings;

/// For a state of the app. It belongs to the root, because the answers arrive in tasks of the root.
/// Dioxus writes a long warning into the log each time such a task uses a signal of a component.
pub fn signal<T: 'static>(value: T) -> Signal<T> {
    Signal::new_in_scope(value, ScopeId::ROOT)
}

/// The same for a value that draws nothing
pub fn value<T: 'static>(value: T) -> CopyValue<T> {
    CopyValue::new_in_scope(value, ScopeId::ROOT)
}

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
    pub fn load(paths: Paths) -> Self {
        let (settings, problem) = load_settings(&paths);
        Self {
            paths: signal(paths),
            settings: signal(settings),
            screen: signal(Screen::Models),
            problem: signal(problem),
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

    /// Whether the user wants to close this program to free memory. `None` if they have never said
    /// anything else than the app itself.
    pub fn closes(self, program: &str) -> Option<bool> {
        self.settings.peek().closes_programs.get(program).copied()
    }

    /// Remembers it for the next time. `None` forgets it.
    pub fn remember_closing(self, choices: Vec<(String, Option<bool>)>) {
        self.change(|settings| {
            for (program, choice) in choices {
                match choice {
                    Some(choice) => settings.closes_programs.insert(program, choice),
                    None => settings.closes_programs.remove(&program),
                };
            }
        });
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
